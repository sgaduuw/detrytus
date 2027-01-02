# CONTEXT.md

The decisions behind detrytus and why they were made. [`AGENTS.md`](AGENTS.md)
says what to do; this file says why things are the way they are.

Each entry gives the decision, the reasoning, and what was rejected.
Add an entry at the end when you make a decision that someone later
might reasonably want to undo: a spec change, a design trade-off, a
tooling choice that constrains future work. If a later entry reverses
an earlier one, say so in both.

Open questions about the ISA live in `docs/isa.md` section 13, not here.

---

## Project direction

### 2026-11-18 · A balanced-ternary machine, not a binary one

detrytus uses balanced ternary (trits of −1, 0, +1), following the Setun
and Setun-70. The appeal is the set of simplifications it allows: no
sign bit and no unsigned types, negation as tritwise inversion,
truncation that rounds to nearest, overflow-free comparison, and a
compare that has three outcomes. `docs/isa.md` section 2 lists them,
along with the costs (halving is not a shift; the outside world is
binary).

### 2026-11-18 · Target an operating system of its own, not Linux

Booting Linux was the first goal and was dropped. C itself assumes a
binary machine: C23 requires two's-complement signed integers, unsigned
integers must use a pure binary representation, and POSIX requires
8-bit bytes. The kernel leans on all of that (bitmaps, flag masks,
power-of-two pages). Running it would mean a binary-compatibility layer
over the ternary core plus a RISC-V-to-detrytus translator, which turns
detrytus into a binary machine with ternary storage.

Instead the ISA stays fully ternary and the goal is a microkernel OS
written for it, as a separate project. Consequence: there is no C
compiler, so the OS starts in assembly and probably wants a small
language of its own later.

### 2026-11-18 · Hardware virtualisation cannot help

macOS Hypervisor.framework and Linux KVM run guests of the host's own
instruction set only. No hardware runs ternary code, so detrytus is
always emulated. Speed comes from the emulator: a Rust port, a JIT, or
a QEMU TCG target, which would give a JIT, a gdbstub and device models
on both platforms.

## The ISA

### 2026-11-18 · 27-trit words and 9-trit trytes

The sizes are powers of three so every field boundary is clean. The only
powers of three near a word size are 9, 27 and 81. 81 trits is a
128-bit-class machine: an emulator would need big-number arithmetic
everywhere and page tables would need many more levels. 27 trits (about
42.8 bits) fits in a 64-bit integer, a full product fits in 128 bits,
and the address space of about 7.6 × 10¹² trytes is ample. A 36- or
41-trit word was rejected because it breaks the power-of-three sizes.

### 2026-11-18 · Centred memory layout, and memory as a ring

A word at address `a` covers `a-1`, `a`, `a+1`, and pages and tables
are centred the same way. Balanced fields are signed, so the low `k`
trits of an address are a signed offset from the nearest multiple of
3ᵏ: centring is what splitting an address by cutting trits gives,
without any adjustment arithmetic.

Address arithmetic wraps, so memory is a ring of 3²⁷ trytes. Because
3²⁷ is a multiple of every unit size, centred units tile the ring
exactly and none straddles the wrap point. A start-based word at the
highest aligned address would wrap round to the most negative one.

Centring is separate from byte order: the low trits sit at the lower
address, the ternary form of little-endian.

### 2026-11-18 · Signs and single trits instead of tables

Where a binary design needs a bit field or a lookup table, the ISA uses
a sign or a trit:

- the sign of a physical page number selects RAM (positive), the boot
  page (zero) or MMIO (negative);
- the sign of a trap cause separates interrupts from exceptions;
- privilege is one trit (−1 user, 0 kernel, +1 machine);
- a CSR number's top two trits encode its minimum ring and whether it
  is writable;
- a page-table entry's valid trit is `0` invalid, `-` pointer, `+` leaf;
- a branch hint, an `aq`/`rl` pair, a vectored trap mode are each a trit.

### 2026-11-18 · One profile, no optional extensions

Every instruction is mandatory. Optional extensions fragment software
(RISC-V's profiles exist to undo that), and a single-implementation
project gains nothing from them. The vector extension is the planned
exception.

### 2026-11-18 · One instruction per major opcode

Each instruction has its own 5-trit opcode (243 available), with no
secondary function field except `tlut`'s truth table. Decode is one
table lookup. Opcode 0 is permanently illegal so execution that runs
into zeroed memory traps.

### 2026-11-18 · `tlut` covers all tritwise logic

One instruction takes a 9-trit truth table and so expresses all 19,683
two-input trit functions, in the spirit of AVX-512's `vpternlog`. AND,
OR and the rest are assembler names for tables. `amotlut` does the same
atomically, replacing RISC-V's `amoand`/`amoor`/`amoxor`.

### 2026-11-18 · Integers and floats share one register file

There is no separate float register file, so a context switch saves 27
words and nothing more. That suits a microkernel, whose context switch
is on the hot path.

### 2026-11-18 · Float comparisons: Kleene predicates plus a total order

IEEE 754 has four relations (less, equal, greater, unordered) and a
trit holds three. `feq`, `flt` and `fle` return `+`, `-`, or `0` when a
NaN is involved, which is Kleene's unknown and maps C's negated
comparisons exactly. `fcmp` uses the IEEE total order, so it always
returns a trit and can feed `br3`. Version 0.2's `fcmp` returned 3 for
unordered; that was replaced because it was outside the trit range.

### 2026-11-18 · Compressed bundles address their second slot with the pc's low trit

A word with opcode +121 holds two 11-trit instructions. Full
instructions keep `pc` a multiple of 3, which leaves its low trit free;
`+` names slot B. Branch targets stay word aligned, and compressed
register fields reach all 27 registers. Variable-length instructions at
tryte granularity were rejected: they would cost a third of branch
reach and complicate fetch with centred words.

### 2026-11-18 · Memory model: RVWMO, simplified

One global order of memory operations, preserved-program-order rules
and three axioms, modelled on RISC-V's RVWMO. It is simpler in two
places: loads from the same address are always ordered, and only three
plain kinds of dependency carry order. Sequential consistency is a
legal outcome, so a one-instruction-at-a-time emulator conforms without
modelling buffers.

### 2026-11-18 · Three-level paging with a one-line root table

Pages are 3⁹ trytes; mid and leaf tables fill a page each; the root
table has 9 entries and fits a single cache line at the centre of the
page `ptbr` names. The first design used a 10-trit root index, which
made the root nine pages per address space, too heavy for a microkernel
with many processes. Accessed and dirty marks are set by the kernel on
a page fault, which keeps the walker simple.

### 2026-11-18 · Paging rules filled in from RISC-V (spec 0.4)

Implementing the walker showed that section 9 left the permission
rules, reserved encodings, superpage alignment, page-fault causes and
TLB caching unstated, and still called the walk "two-level". The gaps
were filled with RISC-V's answers, adapted to trits, because they are
well tested and a kernel written against them holds no surprises:

- loads need `R`, stores `W`, fetches `X`, and atomics both `R` and `W`,
  faulting as stores;
- ring 0 never executes user pages and reads them only with `SUA`;
- a superpage's physical page number must be aligned to its size;
- a pointer carries no permissions, a pointer at leaf level is invalid,
  and `-` in a flag trit is reserved, all of which fault, keeping those
  encodings free for later use as the instruction encoding does;
- page faults report the virtual address; walks read physical memory
  and may not read page tables from devices;
- a TLB may keep any successful translation until `fence.vm`, and a
  `fence.vm` that names an ASID leaves global entries alone;
- writing the reserved `ptbr` mode leaves `ptbr` unchanged.

These were proposed in the pull request that implemented paging
(sgaduuw/detrytus#3) and accepted by the owner as written.

### 2026-11-18 · The emulator's TLB never evicts

It keeps every successful translation until `fence.vm`. That is the
strictest legal behaviour, chosen so a kernel's missing `fence.vm`
shows up immediately rather than on a machine with a smaller TLB.

### 2026-11-18 · Trap banks per ring, named with `m` and `s` prefixes

Rings 0 and +1 each have their own trap CSRs, so the kernel handles
delegated traps without touching firmware state. The assembler names
them `mtvec`, `stvec` and so on, following RISC-V's convention.

### 2026-11-18 · Hypervisor support deferred

Ring +1 can host a hypervisor only by trap-and-emulate. Two-stage
translation is open question 3 in the spec, deferred because the OS
does not need it early.

## The emulator and assembler

### 2026-11-18 · Python first, Rust later

The ISA is still moving, and Python is quickest to change. The emulator
runs about 600,000 instructions per second (measured on a 600,000-step
loop: 0.95 s including startup, after the refactor). A Rust port is
planned once the design settles and the kernel needs the speed.

### 2026-11-18 · `isa.py` is the single source, checked against the spec

The assembler, disassembler and emulator all read one instruction table,
and a test parses the spec's tables to keep the two in step. Two
descriptions of one encoding drift unless something compares them.

### 2026-11-18 · Instruction semantics in an explicit table

`execute.py` maps each mnemonic to a handler, and the package refuses to
import if an instruction lacks a handler or vice versa. It replaced
looking up methods by constructed names (`"_op_" + name`), which failed
only at runtime and hid the calls from type checkers.

### 2026-11-18 · Code-quality gates

Strict mypy, ruff with a hand-picked rule set (not ruff's full set,
whose findings are mostly style opinions), complexity at most 10,
absolute imports only. Ruff's N818 (exception names ending in `Error`)
is switched off: `Trap`, `Halt` and `StepLimit` are machine events, not
errors.

### 2026-11-18 · Emulator behaviour outside the ISA

- `tvec = 0` means "no handler installed": the emulator stops with an
  unhandled-trap message. Address 0 is the reset vector, so no real
  handler lives there.
- `time` advances one tick per step, so runs are deterministic. `wfi`
  skips ahead to the earliest enabled timer, since a lone hart has
  nothing else to wait for.
- The decode cache is keyed by word value, so it can never be stale and
  `fence.i` is a no-op.
- Devices: the console at page −1, power-off at page −2
  (`docs/platform.md`).

### 2026-11-18 · CI action versions

CI pins `actions/checkout@v7` and `astral-sh/setup-uv@v10.3.3`, both on
Node.js 24. setup-uv stopped publishing floating major tags after v7,
so it has to be pinned to an exact release and bumped by hand.

### 2026-11-18 · The debugger lives in the emulator, not in GDB

GDB and LLDB know nothing of a ternary machine, and teaching them
(register layouts, disassembly, address arithmetic) is far more work
than a debugger of our own. `detrytus debug` has an engine with no user
interface, which tests drive directly, and a shell on the standard
library's `cmd` module. It reaches the hart through two hooks, one on
data accesses and one on trap entry, which cost one `None` check each
when no debugger is attached.

Inspection is kept free of side effects: memory reads go through the
page table without filling the TLB (`Hart.probe`) and never touch device
registers (`Bus.peek`). A debugger whose looking changes the program
would hide exactly the TLB and device bugs a kernel author needs it for.

The ISA's own debug triggers (spec 8.6) are separate: they are for the
OS's debugger and remain unimplemented.

### 2026-11-18 · Sections are placed explicitly; no linker yet

A section gets its address the first time it is used and never moves.
Letting one section follow the end of another would make addresses, and
so the sizes of instructions like `li`, depend on layout, which the
two-pass assembler is built to avoid. Separately built images share no
symbols; they agree on addresses by convention, typically constants in a
shared include file. A linker with relocations can come if that stops
scaling.

### 2026-11-18 · Images pack five trits to a byte

The `.dti` format stores trytes as packed trits, 5 to a byte (3⁵ = 243 ≤
256), which wastes about 5% instead of the 44% of a byte per tryte. It
carries labels and constants so the debugger can still name addresses.
When images are merged, overlapping trytes are an error, and a name
defined differently in two images is dropped rather than guessed.

### 2026-11-18 · Numeric local labels follow the GNU assembler

`1:` may be defined repeatedly; `1b` is the nearest at or before the
line (a label on the same line counts) and `1f` the nearest after. The
convention is familiar from other assemblers, and the assembler renames
each one to a unique `.L` name before layout, so nothing downstream had
to change.

### 2026-11-18 · Sections can run somewhere other than where they load

`.section NAME, LOAD, RUN` emits a section at its load address but lays
it out, labels included, at its run address, like a linker's separate
load and virtual addresses. trylobite's kernel needed it: loaded into
physical pages and run four pages lower, its labels were physical, so
code had to reach its own data pc-relatively and the debugger could not
name kernel addresses. The two addresses must differ by a multiple of 3
to keep words aligned in both. `.words N` arrived with it, for the
kernel's process table: unlike `.zero`, it starts at a word centre.

### 2026-11-19 · Translation caches what it has already checked

Paging made the emulator about six times slower: trylobite's demo ran in
3.1 s against about 0.5 s of work unpaged, because every access decoded
`ptbr` into a new object, re-extracted each flag trit of the leaf entry,
and built a `Trap` whether or not it faulted. Now `ptbr` is decoded when
written, a leaf's flags are parsed once, and the MMU keeps the result of
each permission check keyed by (ASID, page, access, ring, `SUA`). That
cache is derived from the TLB and cleared by every `fence.vm`, so it never
outlives a TLB entry and the never-evicting TLB's stale-until-fenced
behaviour is unchanged. Measured on trylobite's `demo.s`, three runs
each, same machine: 3.07 to 3.20 s before, 1.21 to 1.28 s after; an
unpaged loop is unchanged.

### 2026-11-19 · The implementation moves to Rust, built for an all-Rust end

Speed is now the limit on trylobite, and the design has held up under a
real kernel, so the emulator moves to Rust (`docs/rust-plan.md`). The
owner's aim is to end with Rust alone, so the plan is shaped to make
Python removable rather than permanent:

- **A pure Rust core crate**, with no Python dependency: the part that
  survives.
- **PyO3 bindings in a separate crate**, as scaffolding that lets the
  Python tools and tests drive the Rust core until each is ported, then
  deleted. A Rust core used only through Python would have left the
  tools and tests to rewrite at the end; a standalone Rust tool from day
  one would have meant porting the assembler and debugger before
  anything was usable.
- **A conformance suite stored as data** (assembly plus expected
  results), so tests outlive the language they were first written for.
- **Both cores compared**, by the suite and by differential runs of the
  full machine state, while both exist.

The work stays in this repository, and the Python core remains the
reference until the switchover.

### 2026-11-19 · Conformance cases are one TOML file per topic

The plan sketched a case as an assembly file plus a TOML file of
expectations. Most cases are a few lines, so a pair of files each would
have meant 176 files for what fits in eight; instead a TOML
file holds many cases, each with its program inline (or naming files to
assemble, as the example cases do), and shared assembly lives beside
them as includes. Choices that keep cases portable to the Rust runner:

- **The whole machine state is in the source.** The paging tests used to
  build page tables by poking memory from Python; the cases place them
  statically with `.org` and `.word` instead, through `paging/tables.s`.
- **Only observable state is checked**: outcome, console, ring,
  registers by name, CSRs (read with ring +1's privilege) and physical
  memory. Nothing about the TLB's or caches' insides; a stale
  translation is checked by what a load returns.
- **Strict format.** Unknown keys are errors and each case names exactly
  one outcome, so a misspelt expectation fails rather than passing
  unchecked.

Before deleting the Python tests, the suite was checked against 25
deliberate emulator bugs (permission checks, cache keys, fences, ASIDs,
trap entry, the timer, vectored mode). It caught all of them once four
cases were added; three of those bugs, vectored dispatch ignored, `PIE`
not saved, and an ASID-scoped fence flushing every ASID, had also passed
the old Python tests.

### 2026-11-19 · The Rust core's first shape (phase 2)

`rust/core` runs the unprivileged instructions: everything in sections
7.1 to 7.10 and the system instructions that need no CSRs. Choices made
on the way:

- **Devices are built into the bus**, not plugged in through a trait:
  the platform has two (console, power), and a trait object would cost
  an indirect call on every device access for flexibility nothing uses.
- **Memory is pages of `i16`, allocated on first write**, the Rust form
  of the Python core's sparse dict.
- **Without CSRs no trap handler can be installed**, so every trap is
  unhandled, exactly as in Python for a program that leaves `tvec` at 0.
  Instructions that need CSRs or rings (`csrr*`, `tret`, `wfi`,
  `fence.vm`) stop the machine as unsupported.
- **The Rust runner defers by list, not by luck.** Cases could come back
  unsupported only if they were named in `PHASE_3` (removed in phase 3);
  any other case that did failed, as did any wrong answer anywhere.
- **Images are generated by Python and committed**, with a Python test
  rather than a CI step checking they are current, so a stale image
  fails the same `uv run pytest` a contributor already runs.

The Rust side was checked as the Python side was, with deliberate bugs:
20 of 21 were caught after three new cases, `divr` with a negative
divisor, `tlut` with an asymmetric table (`tmin` is symmetric, so it
cannot tell its operands apart) and branches far enough to need every
offset trit. The one left, `instret` miscounted, cannot be seen without
CSRs and waits for phase 3.

### 2026-11-19 · The Rust core reaches the Python core (phase 3)

Traps, delegation, interrupts, the timer, single step, CSRs and paging
are in `rust/core` (`privileged.rs`, `mmu.rs`), and all 95 conformance
cases pass on it. Choices made on the way:

- **The entropy CSR follows the Python core's stream exactly.** Seeded,
  Python reads `random.Random(seed).getrandbits(48)`, a Mersenne
  Twister. The Rust core implements the same generator and seeding
  (`entropy.rs`, checked against values from CPython), so the two cores
  read the same "random" values and phase 4's step-by-step comparison
  needs no exception for them. The conformance suite still does not
  pin entropy values: they are a property of these emulators, not of
  the ISA.
- **The same TLB, cache and check order as Python**, including the
  checked-translation cache keyed by (ASID, page, access, ring, SUA),
  so stale-translation behaviour is identical.

The deliberate-bug check was rerun on the Rust side with the 25 Python
mutations plus 8 more (delegation, `tret`, single step, `ip`, CSR
privilege, `wfi`). Two got through, and new cases now catch both, in
Python as well: that only the software trit of `ip` is writable, and
that writing a read-only CSR is illegal. Only the control (entropy
fixed at 0) is uncaught, as intended.

trylobite's demo runs about 16 times faster on Rust: 0.066 to 0.082 s
against 1.14 to 1.20 s, three runs each, whole process, same output and
293,537 steps on both.

### 2026-11-19 · Bindings as an optional package, and the cores compared step by step (phase 4)

The plan had the Python package built with maturin, so that installing
it compiled the Rust core. That would have made a Rust toolchain a
requirement for anyone installing detrytus, trylobite's CI included.
The owner chose a separate, optional package instead: `detrytus-rs`
(`rust/py`, PyO3), installed with `uv pip install ./rust/py`.
`detrytus/rust.py` wraps it in the Python Machine's interface (load,
run, console, registers and CSRs by name, physical memory), and
`detrytus.machine.create` picks a core by argument or
`DETRYTUS_BACKEND`. The debugger and `--trace` need the Python core's
hooks and stay on it; the plan moves debugging into the Rust core later.

`tests/test_differential.py` steps both cores through the same program
and compares their whole architectural state after every step: all the
conformance programs and 300 random programs built from legal
encodings, with handlers that skip whatever traps. Run against
deliberate bugs that the conformance suite missed (in `cmpi`, `roti`,
`amomin`, `csrrtmin`, `lzt`, `instret` counting in the user ring, and
entropy), it caught all seven, and nine new cases now let the suite
catch them on its own. The one bug neither caught, capping a binary
right shift at 62 bits, cannot be observed: words never exceed 2⁴².

trylobite's 21 tests pass on the Rust core through the bindings, in
1.4 s against 16.7 s, run from a copy whose test helper calls
`create()`; trylobite itself still calls `Machine` directly.

`tests/helpers.py` is gone: its users were the CPU and MMU tests that
moved into the conformance suite.

### 2026-11-19 · The Rust command starts with `run`, held to the Python one's output

`rust/cli` builds a `detrytus` binary whose `run` takes `.dti` images
(sources need the assembler, still Python, and get a message saying to
make an image with `detrytus asm -o`). It copies the Python command's
behaviour exactly: console output streamed as the program runs, the
same `--ram-pages`, `--max-steps` and `--stats`, the same messages for
traps, step limits and overlapping images, and the same exit statuses
(the program's code, or 65, 66, 69, 70, 124, 2). Rather than a separate
set of Rust tests, `tests/test_cli_parity.py` runs both commands on
every conformance image and compares stdout, stderr and status, so the
two cannot drift apart unnoticed; it caught a one-character change to a
message when tried. The one allowed difference is the wording of an
operating-system error, such as a missing file, which each language
phrases its own way.

It runs trylobite's demo in about 0.06 s, against about 1.15 s for the
Python command.

### 2026-11-19 · The Rust assembler copies the Python one exactly

`rust/asm` ports the assembler, and the Rust `detrytus` gains `asm`;
`run` takes sources. The target was not "assembles the same programs"
but the same output for the same input: identical image bytes, listing
text, error messages and exit statuses, checked by
`tests/test_cli_parity.py` on every conformance program, the examples
and a corpus of 83 broken snippets that covers every error the
assembler raises. That meant reproducing some Python details on purpose:
`json.dumps` for image metadata, `repr()` quoting in messages,
`str.splitlines()` line endings, the order fields are checked in when
encoding, and `Path.resolve()` for includes.

Three of those details went when a second assembler, in Tryst, was to
give the same output (2026-12-31): Python's line ends and blanks, its
`repr()` of characters past ASCII, and its unbounded integers. Only
ASCII characters are more than text, and a value fits 54 trits, a
`DWord`: the largest one met in either repository's sources is 3²⁷
(MEASURED). A distance past the 128 bits used until then had been left
for the linker even with none to run, so a jump that far assembled as a
jump to itself; it is an error now. An address past a word was accepted
though no hart reaches it, and 300 nested parentheses overflowed the
stack of a debug build's test thread (MEASURED); both have a limit.

Two things the comparison turned up. The Rust writer first left the
last packed byte unpadded, where Python pads with zero trits (each still
adds 1); the very last byte of every image differed. And `.align` with a
negative power silently made the Python assembler's address a fraction;
both assemblers now refuse powers outside 0 to 27 (3²⁷ already spans
every address).

With a Rust assembler the Rust conformance runner assembles its own
cases (`rust/conformance`), so the Python-built images in
`conformance/build/` and their regeneration step are gone. The
assembler's own tests moved into the suite where a program can show
them: `conformance/asm/` holds its error messages (a new `asm_error`
outcome, with `asm_error_line`) and its layout rules, run and observed.
What only a tool shows, the listing text and include files on disk,
stays in Python tests and the parity test. Deliberate bugs in the Rust
assembler were all caught by the suite or the parity test once three
cases and a snippet were added, except one that cannot be observed.

### 2026-11-19 · The Rust debugger: events from the core, output copied from Python

`detrytus debug` in Rust is a port of the Python engine and shell. The
plan put debugging in the core; what went in is small: when
`Hart::events` is on, each step records the instructions it executes,
the data accesses it completes and the traps it enters, and the
debugger reads that list to stop at watchpoints and caught traps and to
trace. The core also gained `probe` and `Bus::peek`, which read memory
without filling the TLB or touching devices. Breakpoints need nothing
from the core: the debugger checks the pc between steps.

As with the assembler, the target was identical output, so the shell
copies Python's `cmd.Cmd` line parsing and its `help` text (cleaned
docstrings and the column layout). `tests/test_cli_parity.py` runs ten
scripted sessions on five programs (one with two labels at an address,
one that crashes, one loaded from an image) and three interactive ones
over stdin, and compares every line. Ten deliberate bugs in the Rust
debugger were all caught once three of those were added.

Porting found two Python bugs, both fixed: `$r-3` was read as `$r`,
because the register pattern tried names before numbered registers, so
the documented form never worked; and `csr` with an unknown number let
the CPU's internal trap escape and crash the debugger, where it now says
`no CSR N`.

### 2026-11-20 · The switchover: how trylobite and installs move off Python

With every Python tool matched by a Rust one, phase 6 removes Python.
Two choices, the owner's, made on my recommendation:

- **trylobite's tests stay in Python but call the `detrytus` binary**
  as a subprocess (`asm`, `run`, and `debug` scripts for memory), rather
  than being rewritten in Rust. trylobite keeps pytest and needs no
  Rust code of its own.
- **detrytus installs with `cargo install`** (from a checkout or from
  git), with trylobite's CI pinning a commit. Prebuilt release binaries
  would be friendlier but need a release workflow; they can come later.

Done in three steps: Rust the default in the docs, trylobite moved,
then Python removed. The first step adds `xp`, examine-physical, to
both debuggers: one trylobite test reads a page table in physical
memory after the run, which it did through the Python machine object,
and `examine` reads through the stopped program's page tables instead.

### 2026-11-20 · Python removed; what replaced its tests

The last step of the switchover deletes the Python package, its tests,
the `detrytus-rs` bindings and the step-by-step comparison of the two
cores. Nothing they checked was dropped:

- **The command's output** is held to 171 golden transcripts
  (`rust/cli/tests/golden/`): listings, a corpus of broken source, run
  output and traces, debugger sessions, includes, merged files, a
  damaged image and illegal encodings. Each was recorded from the Rust
  command after checking the Python one printed exactly the same, so the
  parity the comparison tests enforced is now a fixed record.
- **Machine and assembler behaviour** stays in the conformance suite,
  whose format the Rust runner now checks as strictly as the Python
  runner did.
- **The spec** is checked by the Rust spec test, which gained the CSR
  numbers and all seven truth tables that only the Python test covered.
- **`run --trace`**, the one Python feature the Rust command lacked,
  was added first, and its output matched Python's on every conformance
  program.

The comparison of the two cores step by step has no successor: with one
implementation there is nothing to compare. The entropy source still
reproduces CPython's stream for a given seed, which no longer matters
but costs nothing.

Development now needs only a Rust toolchain; CI is one job of `cargo
fmt`, `clippy` and `test`.


### 2026-11-20 · Multiple harts: the proposal

ISA 0.5 (draft) describes machines with more than one hart; the
platform's hart controller is written down but not built. The choices,
for review:

- **One clock.** `time` is shared by every hart; `timecmp` stays per
  hart, so each has its own timer.
- **No private memory.** All memory is shared and coherent under the
  existing memory model. Per-hart data lives in RAM, found through
  `hartid`, `scratch`, `tp` or the start argument. A region every hart
  sees "at once" adds nothing that coherent RAM does not already give.
- **Mailboxes for fast messages.** One store queues a word for another
  hart and rings its software interrupt; nine deep, and a send that
  cannot be delivered is reported, never dropped silently. Big payloads
  go by pointer into shared RAM.
- **Threes.** Hart numbers are balanced and tree-shaped: the low trit is
  the place in a triad, the next the triad's place in a nine. Hart 0 is
  the centre and boots; other harts start stopped, so firmware does not
  park them. Group sends address a subtree. The reference platform
  allows 729 harts, one page of slots, with pages reserved beyond.
- **Hot-plug** is cooperative: the platform announces an added hart or
  asks for one to go; only a hart can stop itself, and only a stopped
  hart is removed.
- **Flushes stay local.** `fence.vm` and `fence.i` act on one hart;
  shootdown is done with messages, as on RISC-V.

Open: a wait-on-word instruction like Zawrs, and whether hart 0 may
ever be removed (isa.md 13).

### 2026-11-20 · Multiple harts: how the emulator runs them

The hart controller of platform.md is built. Choices the proposal left
to the emulator:

- **Rounds.** Each step, the clock advances once and every running hart
  takes one instruction, in hart-number order. Steps count rounds. This
  keeps runs deterministic and the clock shared, and with one hart it is
  exactly the old machine: every existing transcript and case passes
  unchanged.
- **`wfi` really waits.** With one hart, skipping time to the next timer
  was enough. With several, a hart that ran on after `wfi` would rarely
  line up with the others waiting, so time would never skip. A waiting
  hart now sits rounds out until an interrupt is pending and enabled in
  its `ie`; when all wait, time jumps to the next timer or hot-plug
  change, and if nothing could wake them, they return at once.
- **Interrupt routing.** The doorbell and hot-plug lines show in ring
  +1's `ip`, or ring 0's when `ideleg` says so, as a trap routed by
  `ideleg` would be.
- **Reservations live on the bus.** Any store by another hart to a
  reserved word breaks the reservation, so `lr`/`sc` loops are correct
  across harts. A hart's own stores leave it alone.
- **Stopped harts keep their last state** in the emulator, for tools to
  read, though the ISA says they hold none: a start replaces it.
- **Debugger.** It still shows and steps hart 0 only; selecting harts
  and hot-plug commands are the next step.

### 2026-11-20 · Debugging several harts

The debugger keeps the machine's rounds: a step runs every running hart
one instruction, so a session reproduces a run exactly. One hart is in
focus for inspection, and any hart can stop the run: a breakpoint,
watchpoint or caught trap on another hart moves the focus there, as an
all-stop debugger does. Stepping a single hart while the others wait
would be legal under the memory model, but would make a debugging
session diverge from `run`, which is worth more.

### 2026-11-21 · Waiting on a word: the proposal

ISA 0.6 (draft) proposes `wrs`, opcode −28 held, written beside the
atomics (7.9) but kept out of the opcode table until accepted, since a
table row and its implementation go in together. Multi-hart trylobite
showed the need: a hart waiting for the kernel lock spins on `amoswap`,
which on real hardware burns power and bus bandwidth, and in the
emulator burns steps.

- **Reservation, not value.** `wrs` waits on the word the last `lr`
  reserved, as RISC-V's Zawrs does. The alternative, "sleep while the
  word at rs1 equals rs2" (closer to a futex or x86's `umwait`), is one
  instruction instead of two, but needs a watched-address mechanism of
  its own. The reservation already is one: `sc` needs it tracked and
  broken by other harts' stores, and the emulator keeps exactly that on
  the bus. It also pairs naturally with `sc` for taking the lock once it
  comes free.
- **No lost wake-ups.** Check the value after `lr`; a store between the
  `lr` and the `wrs` breaks the reservation, so `wrs` returns at once.
- **Ends like `wfi`, plus a deadline.** An enabled pending interrupt
  ends the wait (so a user program cannot keep a hart asleep past the
  kernel's timer), as does a lost reservation, or `time` reaching `rs1`
  when `rs1` is not `r0`. One instruction with an optional deadline
  rather than Zawrs' pair (no timeout, short timeout); the register
  convention, `r0` for none, is the one `fence.vm` already uses.
- **The deadline stays**, at the owner's suggestion: a hart waiting on a
  busy holder can give up after a while and try other work, such as the
  next run queue's lock once trylobite has one per triad, or work to
  take from a neighbour. The timer could end the wait instead, but the
  kernel uses it for scheduling slices, and borrowing it for every
  bounded wait would mean saving and restoring `stimecmp` each time.
- **May be a no-op**, like `wfi`: correct code loops anyway, so a simple
  core need not implement waiting at all.

If accepted: the emulator treats a hart in `wrs` as waiting until its
bus reservation is gone, an interrupt is pending, or the deadline, which
also joins the moments the clock may skip to when every hart waits;
conformance cases cover each way out; trylobite's lock waits with `wrs`
instead of spinning.

### 2026-11-21 · `wrs` accepted and built

The owner accepted the proposal above; `wrs` is now in the opcode table
(−28) and the core. ISA 0.7. In the emulator a hart in `wrs` waits like
one in `wfi`, and also runs again once the bus no longer holds its
reservation or its deadline has come; deadlines join the moments time
skips to when every hart waits. With no reservation, `wrs` does not wait
at all. The `TW`-like trap bit stays open, now covering `wfi` too.

### 2026-11-21 · `csrw` from zero is refused (proposal)

A CSR instruction whose `rs1` is `r0` reads and does not write (isa.md
7.12), so the `csrw csr, rs` pseudo, which expands to `csrrw zero, csr,
rs`, turned `csrw csr, zero` into a read that changed nothing. It
assembled silently and cost trylobite two bugs: trap entry never
cleared `sscratch`, and a lock routine never cleared `sie`. The
assembler now refuses `csrw` whose source is `r0` under any name. The
raw `csrrw rd, csr, zero` stays legal, because it is the documented read
form (`csrr` expands to it) and its spelling shows `zero` in the source
slot. Only the pseudo is refused, because its name promises a write.
The other CSR instructions with `r0` as the source are left alone: no
pseudo hides them. This is a change to assembler syntax, so it is the
owner's call.

### 2026-11-21 · Console input from a file, fed up front

The core always had a console input queue, but only the conformance
runner filled it, so `run` and `debug` gave programs nothing to read.
trylobite's next milestone is a shell, which needs input it can be
tested with. `--input FILE` (on both, `-` for stdin with `run`) queues
the whole text before the first step, and the debugger's `input TEXT`
adds more by hand.

- **Up front, not live.** Reading a terminal key by key would need raw
  mode and would make a run depend on how fast someone types, which
  breaks the deterministic runs every transcript and test relies on.
  A program that finds no input sees −1, exactly as before.
- **`restart` queues the `--input` text again**, as it replays hot-plug
  changes, so a restarted session is the same run. Text from `input` is
  not kept: it was typed at a moment of the old run, and replaying it
  at the start would be a different run.
- **`debug --input -` is refused**: the debugger reads its own commands
  from stdin.
- **No escape for a trailing space in `input`.** The debugger trims its
  arguments, as Python's `cmd` did; `\s` writes a space instead.
- **Test the sign.** A code point is never negative, so `examples/echo.s`
  ends on any negative read with one `br3` (negative: done, zero: NUL,
  skipped, positive: a character) instead of comparing with −1. On a
  balanced machine −1 is an ordinary value, and a convention keyed to
  the sign leaves room for more than one "no character" later.

### 2026-11-21 · Device interrupts and a block device (proposal)

isa.md 12.3 listed an interrupt controller and a block device as still
to come. trylobite now has a shell whose `getc` can only report "none",
because nothing tells the kernel that input arrived, and it has no
storage for a file system. `platform.md` proposes both devices, marked
proposed until the owner accepts them. No ISA change: devices use the
external interrupt, cause −2, that the ISA already reserves for them.

- **A pared-down PLIC.** Claim and complete, one target hart per
  source, no priorities. Priorities and several targets matter when
  many harts compete for many devices; trylobite runs its kernel under
  one lock, so they would be unused weight. Claim and complete are kept
  because they let a handler serve every source in one entry and make
  level-triggered sources safe.
- **Level-triggered.** A source is pending for as long as its device's
  condition holds, so nothing is lost between claim and complete and
  there is no edge to miss when a source is masked.
- **Hot-plug stays where it is**, on the same cause through EVENT, so
  trylobite's hot-plug code is untouched. Folding it in as a source
  would give one dispatch path and can come later.
- **Console states named, compared by name.** A kernel that sleeps until
  a key arrives must also know when none ever will, or a shell at the
  end of its input sleeps forever. Console in reading −1 for both could
  not tell them apart. The proposal keeps −1 as `CONSOLE_EMPTY` and adds
  −2 as `CONSOLE_CLOSED`, using the room the sign convention left:
  programs test the sign and are unaffected, and only the kernel tells
  the two apart, by name. The owner asked that neither number be
  compared with directly. Rejected: a separate status register, which
  costs every read a second access.
- **A block is one page.** The kernel's allocator already hands out
  pages, and a transfer never needs an offset within a page. Smaller
  blocks (729 or 2,187 trytes) would waste less on small files.
- **Large transfers coalesce.** One command moves COUNT consecutive
  blocks through a scatter list of pages, and costs a fixed setup plus
  a little per block, so gathering a large write into one command pays,
  as on a real disk. The owner asked for this over one block per
  command. The list means the kernel never has to find contiguous
  physical pages.
- **Two bytes per tryte in the backing file.** Easy to seek and patch
  with ordinary tools. Because the device writes whole commands, a
  packed form (five trits per byte, about 10% smaller, like `.dti`)
  would gain little and lose that.
- **A fixed transfer time.** Deterministic runs, and a real wait for a
  kernel to fill.
- **The mailbox's "0 if empty"** is documented rather than changed:
  COUNT already tells an empty mailbox from a message of 0.

If accepted, in order: the controller and console states in the core,
with conformance cases for claim, complete, routing and masking; the
block device and `--disk`; then trylobite sleeps in `getc` and gains a
disk driver.

### 2026-11-21 · Device interrupts and console states built

The owner accepted the proposal above. The interrupt controller and the
console's two states are in the core; the block device follows.

- **The controller keeps no pending bits.** It holds ENABLE, ROUTE and
  which sources are in service; the bus asks the devices for their
  lines whenever a hart's external interrupt or a controller register
  is read. That is what level-triggered means, and it leaves nothing
  to fall out of step with a device.
- **`run` closes the console from the start**, behind whatever `--input`
  queued, since reads take the queue first. The conformance runner does
  the same unless a case sets `console_open`, which gives the
  debugger's behaviour; the debugger closes it on `eof`.
- **`eof`, not `close`**, as the spec named it. `EOF` (end of the command
  file, or Ctrl-D) still quits; commands are case-sensitive, as before.

### 2026-11-21 · The block device built

The last device of the accepted proposal.

- **The core touches no files.** It holds a `Disk` (blocks in, blocks
  out); the command line gives it the file and the conformance suite a
  disk in memory (`disk_blocks`), so the core keeps its no-dependency,
  no-I/O shape and every case is self-contained.
- **A command finishes at the start of a round**, before any hart
  steps, and the clock skips to that round when every hart waits, as it
  does for a timer. So a kernel that sleeps in `wfi` waiting for the
  disk costs nothing to emulate.
- **The list is read when the command starts and checked whole.** A
  word that names no RAM page, a list that is not word-aligned, or a run
  off the end of the disk fails the command at once and moves nothing.
  Memory with nothing behind it reads 0, which names no page, so a list
  pointed at a device fails without a separate check.
- **A read breaks reservations on its pages**, as a store would, so an
  `lr`/`sc` pair across a DMA read fails rather than succeeding on
  stale data.
- **The file is checked when it opens**, for an odd length and for
  values outside a tryte, so a bad image is a startup error rather than
  garbage in RAM later. A write error later is reported once on stderr
  and the run goes on, as a real disk's error would not stop the CPU.

### 2026-11-21 · The compressed table, set against measured code

`--mix` (`asm` for what is written, `run` for what executes) measured
trylobite's kernel and programs and its test suite against the first
table. ISA 0.8 adds four kinds of form, chosen by Eelco from the
instructions most often left without one:

- **`c.jal`** (op 13, CJ): calls were 7% of the static code, none
  compressible, and every call in a kernel fits ±3,280 words.
- **`c.beq`/`c.bne`/`c.blt`/`c.ble rd, rs, f`** (ops −1 to −4, CR):
  loop-closing branches compare two registers and jump back a few
  words. `f` is the offset, ±4 words. `bgt` and `bge` swap registers
  instead of taking opcodes. In the test suite these branches were a
  quarter of everything executed (page clearing and copying).
- **`c.sys` and `c.tret`**: new `f` values of op 3, no new opcode.
- **`c.lip rd, imm`** (op −5, CI): `li` of a page multiple, which is
  how device addresses and `PAGE` are loaded.

Together: 51% to 64% of trylobite's instructions compressible, and an
estimated 13% to 21% of its words saved by bundles. 8 of the 27 slot
opcodes stay free. Forms trylobite never uses were kept, since one
hand-written kernel is a narrow measure; a compiler's output may argue
differently. Left out: `lw`/`sw` with small offsets (about 1%, since
structure offsets are larger than 2 trits reach) and `la` (an `auipc`
and `addi` pair, 12% of the static code), which wants gp-relative
addressing rather than a slot.

### 2026-11-21 · `.assert` rather than `.error`

trylobite wanted a way for `include/kernel.s` to say "build shell.s or
demo.s" when assembled alone. The assembler has no conditionals, so a
bare `.error` would fire every time. `.assert E, "MESSAGE"` is one
directive instead of a conditional-assembly system: E is checked in
pass two, when every symbol is known, so `defined(NAME)` answers the
same wherever it is asked (and is refused outside `.assert`, where pass
one would see only the symbols so far). Comparisons joined the
expressions so a layout constant can be checked, as in
`.assert PCB_SIZE == 117, "..."`. Conditionals can still come if a
build ever needs to vary its code.

Unknown escapes (`\b`) became errors at the same time: they used to
stand for the character itself.

### 2026-11-21 · The mailbox's empty value (proposal)

RECEIVE read 0 from an empty mailbox, and 0 is also a message, so a
receiver had to read COUNT first whenever 0 could be sent. The
device-interrupts proposal documented that rather than changing it; it
was the one place left that broke the rule the console now follows
(no value is negative, named, and tested by sign).

A sentinel alone cannot fix it, since a message was any word. The
proposal gives up negative messages instead: SEND and GSEND refuse a
negative word (LAST says so), and an empty RECEIVE reads
`MAILBOX_EMPTY`, −1. Messages keep 0 to 3,812,798,742,493, far more
than a hart number, a page or a pointer into a kernel needs, and a
receiver takes a message with one load and a sign test. Keeping full
words with a second register that says whether the last RECEIVE took
one was the alternative; it costs a load on every receive. ISA 0.9.

### 2026-11-21 · What a slot links and where `c.sys` resumes (proposal)

Building the emulator's side of bundles showed three rules the 0.8
table left open, all from the same arithmetic: `pc + 3` is the next
instruction only for a full instruction. From slot B (`a + 1`) it is
`a + 4`, slot B of the following word.

- `jal` and `jalr` link "the next instruction": `a + 1` after slot A,
  `a + 3` after slot B, `pc + 3` as before for a full instruction.
- `sys` sets `tval` to the next instruction, and handlers resume there.
  Adding 3 to `tpc` is wrong for `c.sys` in either slot, and working
  it out from `tpc` would need the kernel to read the trapping word to
  tell slot A from a full `sys`. `tval` was 0 for `sys`, so kernels
  that add 3 keep working for full `sys`. Dropping `c.sys` was the
  other way out; it was added in 0.8 because system calls were among
  the most frequent uncompressible instructions.
- A `pc` ending in `-` traps as misaligned; one ending in `+` whose word
  is not a bundle traps as illegal with that word in `tval`; an illegal
  slot reports the whole bundle in `tval`, and `tpc`'s low trit says
  which slot. ISA 0.10.

### 2026-11-21 · Bundles run (ISA 0.10 built)

The hart runs a slot by expanding it to its full instruction and
decoding that, so a slot has no behaviour of its own to get wrong: the
one table in `compressed.rs` both expands slots and says which slot a
full instruction fits, and a unit test walks all 177,147 slot values to
check the two agree. What a slot changes is addressing alone: the next
instruction (`a + 1` or `a + 3`), the base for branch offsets (the
bundle), and `tval` for `sys`. A debugger's trace shows a slot as the
full instruction it ran. The assembler does not write bundles yet, so
the conformance cases build them with `.word`.

### 2026-11-21 · `c.` mnemonics: bundles written by hand

The assembler takes the `c.` mnemonics as a first step towards writing
bundles, before any automatic pairing. Each takes the operands of its
full instruction less the ones its form fixes, so `c.lwsp a0, 6` means
`lw a0, 6(sp)` (the field holds 2) and `c.lip a0, 2 * PAGE` the value
loaded, not the field: offsets and values read the same as in the full
instruction, and a branch names its label. The assembler encodes the
full instruction and asks the compressed table which slot it is, so
the form's limits live in one place, and a unit test reassembles the
disassembly of every slot value. Two in a row share a word; a label or
any other statement between them starts a new one, a rule simple
enough to see in the source.

### 2026-11-21 · Automatic bundling with `.compress`

Eelco chose directives over a command-line flag: the places that must
stay full width (vectored trap tables, size-checked blocks) are known
in the source, and the build command stays the same. Under `.compress`
the assembler pairs neighbours by the rules `c.` instructions already
follow, and leaves a lone instruction full, since a `c.nop` filler
saves nothing. Short branches make it a fixed point: layout runs with
every candidate allowed into a slot, drops the paired ones whose full
instruction does not fit where they landed, and runs again. The set
only shrinks, so it ends, usually in two or three rounds; an
instruction once dropped is not retried, which can only cost a few
words. A trial build of trylobite with `.compress` around its kernel
and programs (and its syscall return moved to `tval`) went from 1,598
to 1,314 words, 18% smaller, data included, and passed its tests but
one that searched the debugger's output for the letter c.

### 2026-11-21 · gp-relative addressing (proposal, ISA 0.11)

After bundling, `la` (an `auipc` and `addi` pair) was the largest share
of trylobite's code that no slot could take, about 12% of it. No new
full instruction is needed: `addi`, `lw` and `sw` already carry a
16-trit offset, ±21 million trytes, so with `gp` pointing into a
program's data, `la` is one `addi` from `gp` and a global is one load
away. The register was already named `gp` in 4.2; the spec now says
what it means: set once, pc-relatively, never changed, so no function
saves it, and a trap handler with a `gp` of its own swaps it the way it
swaps `sp`. Where it points is left to the program, as `sp` is.

The assembler learns where `gp` points from `.gp E`, which belongs to
a section rather than running on from where it is written. A trial
with a lexical directive broke at once: trylobite's tests append
programs after the kernel's include, and those inherited the kernel's
`gp`. `la gp, ...` stays pc-relative, since it is the instruction that
sets `gp`. The assembler cannot check that the register holds E, so it
takes it on trust, as it takes a section's run address.

Three slot forms came with it, each counting words because globals are
words: `c.lagp rd, imm` (op −6, `addi rd, gp, 3·imm`), `c.lwgp` (op −7,
`lw rd, 3·imm(gp)`) and `c.swgp` (op −8, `sw rd, 3·imm(gp)`). A local
prototype on trylobite (kernel globals reordered so the small ones sit
next to `gp`, each process started with `gp` at its base): 977 code
words before, 910 with `gp` and no new form, 886 with `c.lagp`, and 880
with all three and `la` + `lw` pairs folded into `lw rd, symbol`. The
load and store forms add only 6 words today, but folding without them
loses the `c.lw`/`c.sw` the pair had, so Eelco took all three: folded
code takes an instruction and a register fewer and stays compressible.
5 slot opcodes stay free.

### 2026-11-21 · gp-relative addressing built (ISA 0.11)

The assembler handles `.gp` in a pass of its own (`rust/asm/src/gp.rs`)
between parsing and layout: it follows sections, and rewrites `la` and
a load or store that names a symbol into the one machine instruction
each stands for, an offset from `gp` written as `(symbol) - (E)`.
Layout then sees an ordinary one-word `addi`, `lw` or `sw`, so automatic
bundling needs no change to put it in a `c.lagp`, `c.lwgp` or `c.swgp`
slot, and the listing still shows the line as written. The rewritten
statement remembers its symbol and E, so a distance beyond 16 trits is
reported in those terms rather than as an immediate that does not fit.
The three slot forms are rows of the compressed table like the others;
the emulator runs them through the same expansion.

### 2026-11-22 · A live console for `run`

- **So a kernel can be used, not only replayed.** trylobite's shell
  waits at its prompt for input, but `run` closed the console before the
  first step, so a session ended at the end of `--input`. At a terminal
  (stdin and stdout both one) without `--input`, or with `--live`, a
  thread now reads stdin and the bytes reach the console as they come;
  the end of the pipe, or Ctrl-D at a terminal, closes it. Both
  terminals, not stdin alone, so that a test harness that captures the
  output never gets a live console by accident and waits for a key.
- **The terminal passes every key** (`stty -icanon -echo -isig -iexten
  -ixon`, put back when the run ends): the guest echoes, edits and acts
  on Ctrl-C itself, as on a serial line. Output processing stays on, so
  a newline still returns the carriage. stty rather than a termios crate
  keeps the command free of dependencies; without stty the run goes on
  with the terminal as it is. Ctrl-] stops the machine, as telnet's
  escape, since Ctrl-C now belongs to the guest.
- **No step limit, and no spinning while it waits.** A live run has no
  default `--max-steps`. When every running hart waits with nothing in
  the machine that could wake one (no timer, no block command, no
  hot-plug change), the machine has stalled: `run_until_stalled` stops
  the chunk there, and the command sleeps up to 20 ms for a key before
  running on. Typing is answered within a chunk of 10,000 steps. A guest
  that keeps a timer running while idle never stalls and still costs
  CPU; trylobite turns its timer off while idle.

### 2026-11-23 · A live console paces idle time

- **So a guest that sleeps sleeps.** trylobite's `top` redraws every
  million ticks with a `sleep` that sets a timer. With nothing else to
  run, every hart waits for that timer and the machine skips the clock
  straight to it (Time, platform.md), so on a live console top redrew as
  fast as it could draw. A live run now limits each skip to 20,000 ticks
  (`Machine::set_pace`) and waits 20 ms, for a key, between them: about
  a million ticks a second of idle time. The machine stops a chunk at a
  paced skip as it does at a stall (`take_paced`).
- **Only idle time is paced.** Running, the clock still moves one tick
  per step, faster or slower than a million a second depending on the
  host, so times are only roughly seconds. Tying `time` to the wall
  clock altogether would make runs depend on the host even without a
  live console; a run with `--input` still skips at once and stays
  deterministic. A skip shorter than 20,000 ticks is not slowed at all,
  which covers the disk: a transfer takes 1,000 ticks plus 100 a block.

### 2026-11-23 · Trice, a compiled language, and an ABI

The owner asked for a design for the first compiler. Standard C and
Rust assume binary integers (the first entry above), so the first
language is a C-shaped one built on the machine's own types:
`docs/trice.md`, with the calling convention and data layout it
compiles to in `docs/abi.md`. Both are specs only; the compiler comes
next. The owner settled these choices:

- **The name is Trice** (sources `.tc`, `detrytus tc`). "C3", the
  owner's first idea, belongs to c3-lang, and "Tern" to tern-lang.
- **A boolean has three values**: true (+), false (−) and unknown (0),
  for "not decided" or "not done yet", as isa.md 4.2's boolean trit
  already allows. `&&` and `||` are Kleene AND and OR (`tmin`, `tmax`).
  Conditions must be booleans, with no "nonzero is true": under C's
  rule a stored false (−1) would read as true. `if` and `while` branch
  only on true, as SQL's `WHERE` treats `NULL`, and a `which` statement
  (one `br3`) handles all three cases.
- **Trit-wise operators replace bitwise ones**: `&` is `tmin`, `|` is
  `tmax`, `-` is the only negation (`not` and `neg` are one
  instruction), `<<` and `>>` shift by trits, and `<=>` gives a trit.
  The binary operations stay builtins, for binary data.
- **Overflow wraps**, as the ISA's `wrap`, rather than being undefined.
- **No libc.** The compiler gives only a `sys` builtin; start code and
  helpers are ordinary files a program imports (trylobite's `lib/`).
  What languages share is the operating system's interface, not a C
  library: a later Rust target starts `no_std` over a crate of system
  call wrappers and ports `std` onto the calls directly, so a libc
  would only pull the kernel's API toward C.
- **The compiler is Rust, in this workspace** (`rust/tc`), not a new
  repository: it reuses `rust/asm` to read `.equ` constants from
  imported assembly (so `include/layout.s` stays the one place for
  trylobite's numbers) and to assemble, and trylobite's
  `tools/install-detrytus` installs it with no new pin. It knows the
  ISA and the ABI but no system call.
- **One assembly file per program** until there is a linker. The ABI
  keeps Rust in view: `a0`/`a1` two-word results (slices), builtins
  named after instructions so a `core::arch` module can mirror them,
  and an object format and linker to come, which Rust needs too. Rust
  here will always be binary Rust (a byte per tryte, `i64` in two
  words), so Trice stays the native language.

The first milestone is trylobite's `bin/echo` rewritten in Trice,
passing its tests unchanged; then `bin/wc`.

### 2026-11-23 · The first Trice compiler walks the tree

- **Correct before small.** `rust/tc` checks types as it generates
  code, straight from the tree: values in `t0` to `t6` as a stack,
  locals in frame slots reached from `s0`, the temporaries a call must
  keep pushed around it. trylobite's `bin/echo` comes out at about 80
  words against 21 hand-written. The IR and register allocation of the
  design's milestone 5 are what shrink it; until then the output is
  meant to be obviously right, and easy to read beside its source
  (each statement carries a `# file:line` comment).
- **Comparisons as values need no branch.** `x > y` as a bool is
  `sign(2·cmp(x, y) − 1)` and `x >= y` is `sign(2·cmp(x, y) + 1)`:
  `cmp`, `add`, `cmpi`, with no label, so the assembler can still
  bundle around it. In conditions, comparisons branch directly.
- **Imported assembly is read by the assembler's own parser** for its
  `.equ` values, so a trylobite program writes `SYS_WRITE` and the
  output still says `li a0, SYS_WRITE`; the file is `.include`d where
  the import stands, by a path relative to where the output is
  assembled.

### 2026-11-23 · What porting trylobite's tools asked of Trice

- **The ports came first.** trylobite's wc, grep, head and upper were
  rewritten in Trice before the compiler grew, to see what real
  programs need. They needed none of the features the first compiler
  left out. What they did need was for unused helpers to cost nothing:
  every program imports trylobite's `lib/io.tc` whole, so `upper` carried
  all of it.
- **Unused functions are left out, after checking.** The compiler
  follows calls from `main`, and counts a function that an `asm` block
  or imported assembly names (an operand of an instruction, not a
  comment) as reached, since it cannot see what assembly calls. An
  unreached function is still compiled, so its errors are reported,
  and then dropped with its strings. With no `main` everything is kept.
- **Structs follow abi.md 1.2 exactly**, so a struct global with an
  initialiser is emitted as whole words: the trytes of a word-aligned
  struct are packed three to a word, low tryte first (isa.md 5.2),
  because a label names a word's centre and a leading tryte field sits
  below it. Struct types are kept by name, with layouts in a registry,
  so a struct can point to its own kind.
- **Struct assignment copies**, word by word (or tryte by tryte), and
  as a loop past nine words. Struct values in calls and results stay in
  section 11's list; a function takes or fills a struct through a
  pointer.
- **A call with more than six arguments stores each argument as it is
  evaluated**, the seventh onward where abi.md 2.2 puts them and the
  first six above, then loads `a0` to `a5`. Evaluation stays left to
  right and needs one temporary however many arguments there are.

### 2026-11-23 · Registers before an IR

- **Rules, not an optimiser.** Register allocation proper needs an
  IR. Most of what it would win in these programs comes from a few
  rules the tree walker can follow. Scalar locals go in `s1` to `s8`,
  and leaves keep their parameters in `a0` to `a5`. Variables and
  constants are used in place, with no copy to a temporary. A frame
  pointer is kept only when something is in memory, and with `.gp`
  globals are reached by name. trylobite's `wc` went from 1,618 trytes
  to 1,111 (659 hand-written), and `echo` from 247 to 220 (70).
- **Order stays left to right.** An argument that is a variable is put
  in its register after the arguments that need code, so it must not
  change in between. A register variable is moved early only when no
  other argument assigns to it, and a variable in memory only when no
  other argument calls or assigns. A comparison or sum copies a
  register variable first when its right side assigns to it.
- **A trit in memory is cut to a trit.** `st` keeps nine trits, so a
  `trit` stored from a wider value needs `tex` first. That was missing
  in the first compiler, and so was cutting arguments and results to a
  `tryte` or `trit` parameter or return type. abi.md 2.2 says the
  value travels as itself, so the caller cuts it.
- **Test programs run twice**, with and without a global pointer
  (`tests/bare_gp.s`), and must agree.

### 2026-11-24 · An IR for Trice: assembly over virtual registers

- **The IR is the machine's own instructions.** Code generation emits
  detrytus assembly over virtual registers (`%n`), and the back end
  (`rust/tc/src/alloc.rs`) works on that: liveness, dead code,
  reuse within a block, colouring with coalescing, spills, peepholes,
  frames. A separate IR with its own operations would have meant a
  second instruction selection for no gain on one target. A call says
  how many argument registers it reads (`call f, n`), which is all the
  allocator needs to know of the ABI.
- **Ready for another front end.** Nothing in the back end is Trice's:
  it takes lines of assembly and a few facts about the function (does
  it return a value, how many frame words its locals use). A Rust
  backend (rustc_codegen) would emit the same lines and reuse it.
- **Size, not speed, sets the rules.** Values are not kept over a call
  (a saved register costs two instructions); a function is copied in
  only when that cannot grow the program much. The compressed forms
  shaped the colouring: `rd = rd op rs` fits a slot, so a result
  prefers its operand's register, and a label splits bundles, so
  labels nothing jumps to are dropped. trylobite's `wc` went from 1,111
  trytes to 901 (659 hand-written).
- **A system call changes only `a0` to `a5`.** trylobite's trap entry
  saves and restores every register, as preemption requires, so values
  in temporaries live across `sys`. trice.md 8 states it as what the
  compiler assumes of any operating system.
- **Pointers may be devices.** Only loads of globals by name are
  reused; a load through a pointer is always made, so polling a
  device's register works.

### 2026-11-24 · Objects and a linker

Separate compilation arrived for what a Rust backend will need, and so
that Trice programs can stop compiling their whole library each time
(`docs/linker.md`). The owner approved the work; these choices were
proposed with it:

- **Objects are text.** One line per section, run of trytes,
  relocation and symbol, under a versioned header. A program is a few
  thousand trytes, so size does not matter yet, and text can be read,
  compared and recorded in tests without a tool. A packed form like
  `.dti`'s can follow if it ever does.
- **The assembler makes objects itself** (`asm -c`), rather than
  objects carrying source for the linker to assemble later. Values are
  evaluated as a constant plus whole multiples of bases (sections the
  linker places, external names), and anything with a base left over
  becomes a relocation. Without `-c` the bases never appear, so whole
  sources assemble exactly as before.
- **Five relocation kinds** (a word, an `imm` field, a branch or jump
  offset, and the `lui` and `auipc` pairs) cover every place the
  assembler puts a value, and a relocation adds one base and subtracts
  one, which covers pc-relative values and offsets from `gp` across
  objects. A pair is one relocation, not two: `li` and `la` always emit
  both words together, and the balanced split needs no carry.
- **Placement stays explicit.** The 2026-11-18 entry kept addresses out
  of layout; a linker can let sections follow one another, since sizes
  are settled by then, but an address is still given once, in a source:
  the object that gives a section an address places it, the others'
  parts follow, and an unplaced section follows the one before. No
  linker scripts and no addresses on the command line. trylobite's
  `lib/start.s` already places every program at `V_USER`.
- **No relaxation.** An instruction the linker finishes is never put
  in a compressed bundle, since its reach is unknown when the bundles
  are chosen. A linker that shrinks code after placing it could win
  those slots back; it is not worth its complexity before there are
  linked programs to measure.
- **Undefined names are external**, as in other assemblers, so a typo
  surfaces at link time, at the line that used it.
- **Trice compiles a file on its own** (`tc -c`, trice.md 13) by
  treating what it imports from other `.tc` files as declarations, and
  making everything it defines global. Nothing is dropped as unused,
  since another object may call it. Imported assembly is included only
  by the file that imports it, so start code lands in the program's
  object alone. trylobite's `echo`, linked from `bin/echo.tc` and
  `lib/io.tc`, runs unchanged; it is 339 trytes against 154 compiled
  whole, from the library functions it does not use and the
  instructions the linker finishes, which stay out of bundles.

### 2026-11-24 · Unused code left out at link time

A Rust backend will emit large libraries of which a program uses
little, so the linker now leaves out what nothing uses, as
`--gc-sections` does elsewhere (`docs/linker.md`). The owner chose it
as the next step after the linker; these choices were proposed with it:

- **A part, not a section per function.** `.part` starts an anonymous
  piece of the current section, written in the object as `text:2` and
  so on, rather than asking each function for a uniquely named section.
  Placement is unchanged: a part is one more contribution to its
  section, in source order.
- **What is before the first `.part` is a root**, along with every
  section given an address. Start code needs no marking and plain
  assembly objects behave as before; only code that opts in can be
  dropped. There is no entry-symbol option, matching the rule that
  layout lives in sources.
- **Reachability follows relocations**: a part's own base, or a global
  name to the part that defines it. A part reached only through a
  computed address it never names would be dropped, as with other
  linkers; nothing in detrytus or trylobite does that.
- **Trice parts every function and global** under `tc -c`. Calls
  within a file now cross parts, so they are relocated and stay out of
  bundles; relaxation would win them back. Linked `echo` drops from 339
  to 189 trytes, against 154 compiled whole.

### 2026-11-24 · Linked Trice programs close the gap

Linked trylobite programs were 6 to 23% larger than whole ones. The
owner asked for linker relaxation next; measuring first showed most of
the gap had cheaper causes, fixed here before deciding on relaxation:

- **Imported assembly is a part.** A library's assembly (trylobite's
  `lib/fs.s`) sat before its first `.part`, so every program kept it.
  Now `tc -c` starts a part before each `.include`; placed sections,
  such as a program's start code, are kept as before.
- **A program is compiled as a whole program**, apart from its imports.
  A file defining `main` is called into only by its start code, so it
  exports only `main` (start code may be its own object), drops what
  nothing calls and inlines single callers itself, and its calls are
  ordinary assembled branches that bundling can take.
- With trylobite giving `lib/io.tc` the `.gp` its programs have, linked
  echo is 153 trytes against 154 whole and upper 366 against 375; wc
  957 against 901, grep 1,713 against 1,663 and head 891 against 851.
  What is left is calls into the library, which the linker finishes and
  so are not bundled, and library functions not copied into callers.

### 2026-11-24 · Relaxing linked sources

The owner chose to build relaxation for what the entry above left:
calls into a library, which the linker finishes and so were never
bundled. Choices:

- **Relax by assembling again, not by moving code.** A linker that
  shrinks code itself must know every branch and every `end - start`
  inside a section, which objects settle as constants; recording them
  all would change the format throughout. Instead `link`, given
  sources, assembles them again with the addresses its first link
  found, so the assembler pairs what would fit, and everything within
  a section is laid out afresh by the assembler as always. Objects
  given ready-made are linked as they are.
- **The linker checks every slot.** Two relocation kinds, `slot.a` and
  `slot.b`, put a value into a slot's full instruction and encode it
  again. One that no longer fits where the program landed sends that
  instruction (by file and line) back out of slots, and the sources are
  assembled again; the set only grows, so this ends, as the
  assembler's own pairing loop does. A success with new addresses tries
  again while the program shrinks.
- Linked wc is 933 trytes against 901 whole (957 before), grep 1,689
  against 1,663, head 864 against 851; echo 147 and upper 360 are below
  their whole builds. What is left is library functions not copied
  into their callers.


### 2026-11-24 · Rust through LLVM IR

The owner wants Rust programs on detrytus. A first step runs a
`no_std` Rust program on the bare machine and on trylobite
(`docs/rust.md`). Choices:

- **Translate rustc's LLVM IR, not write a backend.** rustc compiles
  for a built-in 32-bit target and writes textual IR for the program
  and for core; `detrytus ll` reads it, keeps what `main` reaches and
  lowers it to the virtual-register IR Trice's back end already
  allocates. Rejected: a rustc codegen backend, which needs nightly
  compiler internals and breaks with each nightly; WebAssembly, which
  is stable but loses SSA form and needs a base added to every memory
  access; translating RISC-V machine code, which loses the types, so
  every operation would wrap; and a real LLVM backend for detrytus,
  far too large. The IR's text format can change with LLVM versions;
  the reader skips what it does not use, which keeps it tolerant
  (within a line; a top-level line that is not IR is refused since
  2026-12-14, below).
- **Stable Rust.** `-Zbuild-std` (to get core's IR) and
  `-Cpanic=immediate-abort` (so that panics do not pull in
  formatting) are unstable, and `RUSTC_BOOTSTRAP=1` allows them on a
  stable toolchain. That keeps the build to `rustup target add` and
  `rust-src` rather than a pinned nightly.
- **Binary semantics, faithfully.** A byte is a tryte holding 0..255
  and an N-bit integer is held as its unsigned value, wrapped with
  `band` after anything that could leave the range; the binary
  operations of isa.md 7.6 do bitwise work. Keeping a `u32` in one
  word in memory instead of four trytes would be smaller and faster,
  but LLVM freely reads integers as bytes and bytes as integers, so
  that is left until it can be shown safe.
- **Whole program, as one assembly file.** A pointer in static data is
  four trytes computed from a label with `/` and `%`, which only the
  assembler can work out; the linker's relocations are linear. So the
  output is a whole program rather than an object.
- **Not yet:** integers over 32 bits (and so `core::fmt`), floats,
  atomics, more than six argument words. Each is refused by name.
  (64-bit integers and long calls came on 2026-11-25, below.)

### 2026-11-25 · 64-bit integers, and with them core::fmt

The owner approved 64-bit integers next, since `core::fmt` needs them
(`docs/rust.md`, "64-bit integers"). Choices:

- **Two words, low 32 bits first.** A word holds about 42 bits, not
  64. A `u64` becomes two scalars, so everything that only moves
  values (phis, loads, stores, calls, struct fields) already works,
  and only the operations need code of their own. Rejected: one word
  plus an overflow word of other widths, which would make every
  operation a special case.
- **Only what core::fmt needs, refused by name otherwise.** Division
  is by a constant below 2²⁵ (core divides by 10 000 and 100), a
  16-bit digit at a time; shifts are by a constant. A general 64-bit
  divide and variable shifts wait for a program that needs them.
- **Binary alignment where LLVM asks for it.** `fmt::Arguments` keeps
  a flag in a pointer's low bit, so alignment is not a nicety: static
  data gets the assembler's new `.balign N` and aligned allocas a
  base register rounded down at run time with `band`, since the frame
  pointer's value is not known to be aligned. Rejected: keeping every
  frame aligned to 24 trytes, which would touch Trice's frames too and
  waste stack in every function.
- **More than six argument words** go on the stack as abi.md 2.2 says
  (core calls `pad_integral` with eight), and an `alias` is another
  name for what it aliases.

### 2026-11-25 · Smaller Rust programs

The owner approved making Rust programs smaller next, suggesting a
`u32` kept in one word. Choices (`docs/rust.md`, Size):

- **Memory stays a byte a tryte.** LLVM reads integers as bytes and
  bytes as integers (struct copies, a `u64` read as two `u32`s, core's
  byte counting), so a `u32` cannot live in a word in memory without
  proving no such access reaches it, which the IR does not make easy.
  In registers it already is one word.
- **Helpers for 2- and 4-byte loads and stores** instead: a `jal t6`
  to code emitted once, with the address in `t5` and the value in
  `t4`, changing only `t2`..`t6`, which the allocator is told, so the
  rest of the registers survive. That gave most of the saving (rfact
  5 715 to about 4 100 trytes). Rejected: ordinary calls, which would
  make every load spill the caller's temporaries.
- **64-bit helper functions written in LLVM IR** (`lower/wide.ll`),
  lowered like the program and kept only when used. They also lift
  the limits of the first version: any divisor, signed division and
  shifts by a variable amount now work.
- **A bug found on the way:** a 32-bit `shl` by 10 or more could
  overflow the word before its result was masked, since `bsh` wraps
  in ternary. A shift now drops the bits that would leave the type
  first.

### 2026-11-25 · Atomics through one lock

The owner asked for the remaining Rust gaps: atomics, 128-bit integers
and floating point. Atomics first (`docs/rust.md`, Atomics):

- **One lock word per program, every atomic operation done plainly
  under it.** An atomic `u32` is four trytes in memory, a byte a
  tryte, while `amoswap`, `amoadd` and `cas` work on aligned words,
  so the native instructions cannot do a 32-bit atomic add. The lock
  makes atomics atomic against each other on any number of harts,
  which is all Rust promises. Rejected: keeping atomics in words
  (the same objection as for keeping a `u32` in a word: code reads
  their bytes, `AtomicU32::as_ptr` and `from_ptr` hand them out), and
  ignoring atomicity on the grounds that trylobite runs one hart
  (true today, but kernel code and future SMP would break quietly).
- **The expansion happens when the IR is read**, into loads, stores,
  `icmp`, `select` and `insertvalue` between two new operations, lock
  and unlock, so the lowering already handles everything else.
- **A `fence` is nothing**: a hart sees its own accesses in order,
  and the lock orders those of others.

### 2026-11-25 · 128-bit integers as limbs

Second of the remaining Rust gaps (`docs/rust.md`, Wide integers):

- **The two-word code became N-limb code** rather than a separate
  128-bit path: one limb per 32 bits, the same carry, borrow, column
  multiply, digit division and limb-weighted comparison for any width
  up to 256 bits. 64-bit code comes out the same size as before
  (rfact still 3 960 trytes).
- **256 bits, not 128**, because core formats a `u128` by a 256-bit
  multiply by a constant and a shift, its way of dividing by 10¹⁹.
- **128-bit helpers in LLVM IR beside the 64-bit ones**: division a bit
  at a time and `mul` of two unknowns done in line, variable shifts
  built from the 64-bit shift helpers. They return four words in
  `a0`..`a3`, a convention only they use; Rust itself returns a `u128`
  through memory. Rejected: compiler_builtins' `__udivti3` and
  friends, which would pull in much more IR for the same result.

### 2026-11-25 · Floating point from compiler_builtins

Last of the three Rust gaps (`docs/rust.md`, Floating point):

- *Partly superseded the same day: arithmetic, comparisons, sqrt, fma
  and 32/64-bit conversions now run on the binary floating point
  coprocessor (Binary floating point as a coprocessor on the bus,
  below); float.ll kept the libm functions and 128-bit conversions,
  until those were replaced by our own (Our own floating-point
  library, below). No compiler_builtins code is left.*
- **Software floating point, from Rust's own compiler_builtins.**
  The emulator does not run the floating-point instructions isa.md
  specifies, and a ternary FPU is a separate project. rustc already
  lowers `fadd` and friends to `__adddf3` and the rest on a RISC-V
  core without an FPU; doing the same reuses tested IEEE 754 code
  instead of writing it. Rejected: our own soft-float helpers in IR
  (much more code to get right), and floats in balanced ternary (not
  what Rust's `f64` means).
- **The routines live in the repository**, `lower/float.ll`, pruned
  from the IR rustc emits for compiler_builtins and regenerated with
  `lower/float.sh`, so translating a program needs no Rust toolchain
  beyond the one that made its IR. It is third-party code (MIT and
  Apache-2.0, libm from musl), noted in its header.
- **Expanded when the IR is read**, as atomics are: calls, integer
  bit operations for `fneg`/`fabs`/`copysign`, comparisons of the
  `__cmp` results with zero. A `float` is one word of bits, a `double`
  two, so loads, stores, phis and calls need nothing new.
- **The register allocator's coalescing now builds the interference
  graph once** and keeps it up to date as it merges, instead of
  rebuilding it after every merge. The float routines and core's
  float formatting have big functions, and translating the float test
  took 8.7 s; now 0.8 s, with the same output.

### 2026-11-25 · The ternary floating point unit (ISA 0.12)

The emulator now runs isa.md 7.11, the first step of hardware floating
point; binary IEEE 754 for Rust comes next, as a memory-mapped
coprocessor rather than more instructions, so the core stays ternary.

- **Exact, then rounded once.** Every finite float is an integer times
  a power of three, so each operation works out its exact result as
  such a pair (128-bit integers suffice), or keeps enough trits that
  what it drops only decides the direction, and one function rounds.
  The directed modes step one float from the nearest. Checked against
  an exact rational reference on 200,000 random operations.
- **Round to nearest is not quite truncation** (spec change, hence
  0.12). Just above the bottom of an exponent's range the grid below
  is three times finer and its largest value is closer to a value
  that truncates to the bottom significand when that value lies a
  third of a place or more below it. 0.11 said truncation was nearest
  and that only `fdiv` and `fsqrt` could tie; in fact everything can
  tie at that boundary, and `fsqrt` never does. Rejected: keeping
  plain truncation and calling it nearest, which would make the
  format's rounding differ from IEEE's meaning of the word and break
  error bounds at every power of three.
- **NaNs are not propagated**: every NaN result is the default one,
  `E = +364`, `M = 0`, as RISC-V does. There are no signalling NaNs.
- **Underflow is tininess before rounding**, inexact results below the
  smallest normal float.
- **A dynamic rounding mode when `fcsr` holds dynamic or a reserved
  mode is an illegal instruction**, as in RISC-V.
- **`.float` takes decimal literals and rounds them exactly**, with a
  small big-number division, so a constant in a program is the float
  nearest what was written.

### 2026-11-25 · Binary floating point as a coprocessor on the bus

Rust's `f32` and `f64` are IEEE 754 binary floats, which the ternary
FPU cannot stand in for. Eelco chose a memory-mapped coprocessor
(`docs/platform.md`, page −15) over binary instructions in the ISA:

- **The core stays ternary.** Binary floats are foreign to the machine,
  so they live in a device, as x87 once did, and the ISA gains nothing
  binary. Rejected: binary float instructions in the ISA (one
  instruction per operation, but a binary unit in the core), and a
  coprocessor opcode space with its own registers (fast, but more ISA
  for a binary concern).
- **Operands as bit patterns in words**, low and high 32 bits, which is
  how `detrytus ll` already holds floats and 64-bit integers, so
  lowering is a few stores and loads around one OP store. About eight
  instructions per operation, against a hundred or more for the
  software routines.
- **One bank per hart**, so harts need no lock; a kernel saves a
  process's bank like registers.
- **`detrytus ll` uses it** for every operation it has, which
  replaces most of the compiler_builtins calls of the entry "Floating
  point from compiler_builtins"; floats.rs translates to about 29%
  fewer lines. The rest (`floor`, `fmod`, 128-bit conversions) stays
  in software, since in our own code (entry below). The address is the physical one, so an operating
  system maps the page at the same virtual address.
- **Round to nearest even only, no flags, canonical NaNs.** That is all
  Rust's code generation uses. The emulator does the arithmetic with
  the host's IEEE floats, which are correctly rounded in that mode.

### 2026-11-25 · Our own floating-point library

Eelco asked to replace what was left of compiler_builtins in
`lower/float.ll` with our own code:

- **Hand-written LLVM IR, as `lower/wide.ll` is.** About 30 small
  functions: `trunc`, `floor`, `ceil`, `round`, `rint`/`roundeven`,
  `fmod`, `fminimum`/`fmaximum`, and the 128-bit conversions, each
  with a `float` twin. No toolchain, generator script or third-party
  licence is needed. Rejected: our own Rust compiled to IR (needs a
  script and a pinned toolchain to regenerate, and LLVM may turn a
  hand-written `floor` back into `llvm.floor`).
- **Arithmetic on the coprocessor.** Rounding uses its correctly
  rounded adds (2^52 for ties to even), so the functions are short
  and need no rounding logic of their own.
- **`float` versions widen to `double`.** That is exact both ways for
  everything but conversions from 128-bit integers, which would round
  twice; those convert the top 64 bits with a sticky bit at the
  precision wanted and scale by a power of two.
- **Tested against the host** (`rust/tc/tests/float_lib.rs`): edge
  cases and pseudo-random inputs per function, run on the bare
  machine, bit for bit except that any NaN matches a NaN.
- `lower/float.sh` is gone, and `ir.rs` no longer names functions
  nothing reaches (`fma`, `fmin`, `fminimum_num` and kin, which the
  coprocessor does).

### 2026-11-25 · A network device

Eelco asked for a network driver as the first step toward TCP/IP in
trylobite. The machine needed an interface first (`docs/platform.md`,
page −16):

- **Ethernet frames, not packets.** The device moves whole frames and
  knows nothing of IP, as a real NIC, so the whole stack (ARP, IP, TCP)
  is trylobite's to write, which is the point of the exercise. Rejected:
  an IP-level device (a TUN), which would hide ARP and make the frames
  incompatible with every bridge and capture tool.
- **One octet per tryte.** Frames cross to a binary world, so their
  bytes stay bytes, as the coprocessor's values stay bits. A tryte holds
  0..255 with room to spare and software indexes octets directly.
  Rejected: packing octets into trits, which saves memory but makes every
  header field a conversion, for frames that rarely matter in size.
- **Two DMA channels, one buffer each, nine frames waiting in the
  device.** Like the block device: registers, a command, a status, a
  finished state that raises an interrupt until acknowledged. A
  descriptor ring would let a driver queue many buffers, but costs a
  format to specify and a driver to match; the device's nine-frame queue
  covers the bursts a driver will see, and a ring can come later behind
  a new `NET_VERSION`. One interrupt source for both channels, since the
  driver handles both in one place.
- **The send reads the frame at once**, so a failed send says why at
  the command, and the buffer is free straight away. It finishes 100 +
  length rounds later, so a driver has a real wait to fill.
- **The link is looked at every 1,000 rounds**, not every step, so a
  socket costs one system call per thousand steps. While every hart
  waits, time moves to the next look instead of stalling, and with a
  live console those short skips add up to its paced ones, so a kernel
  waiting for packets idles in real time rather than spinning.
- **The outside world over UDP, one datagram per frame.** It needs no
  privileges, works on Linux and macOS, connects two emulators with a
  port each, and is the framing QEMU's `-netdev dgram` and
  `socket,udp=` use, so a QEMU guest (Linux, say) can be the peer that
  answers pings and TCP. A bridge to a host TAP device or a userspace
  NAT can sit at the other end later without changing the emulator.
  Rejected: a TAP device in the emulator (root or a capability on Linux,
  a kernel extension on macOS, and a dependency for the ioctl), and an
  emulator-side NAT like QEMU's slirp (a TCP/IP stack in the emulator,
  which is the thing trylobite is to build). A loopback link keeps runs
  deterministic for tests.

### 2026-11-25 · User-space NAT: `--net user`

trylobite's IP stack wanted the real network. Eelco chose address
translation in user space over a TAP device, which needs root.

- **The emulator plays the gateway**, 10.0.0.1, matching trylobite's
  default address and gateway, so a kernel needs no configuration. The
  link (`rust/cli/src/nat.rs`) reads the machine's frames and turns
  them into host socket calls; nothing in the core changed.
- **TCP is ended in the emulator,** as slirp does: the host side is a
  plain `TcpStream`, and the link speaks TCP to the machine as the far
  host would (handshake after the host's connect succeeds, resets for
  refusals, retransmission on a real-time timer, the machine's window
  respected, one octet into a closed one). Relaying the machine's
  segments raw would need raw sockets and root, the thing avoided.
- **The gateway is the host:** 10.0.0.1 maps to 127.0.0.1, so a test
  can run a server on the host's loopback and reach it from the
  machine, and so can a person.
- **Pings** use an unprivileged ICMP socket where the host allows one
  (Linux's `ping_group_range`, macOS always), else a raw socket for
  root. `std` has neither, so `socket()` is declared by hand, as
  `setsockopt` (the UDP link's buffers) and `poll` (the links' I/O
  thread, #192 PR 2) are too; the descriptor is then an ordinary
  `UdpSocket`. The echo identifier the machine chose is put back on the
  reply, since a ping socket replaces it.
- **No port forwarding into the machine yet,** and no DNS: trylobite
  has no resolver. Either can come when wanted.
- **The connect runs on a thread,** one per connection, so a slow
  connect never stalls the machine; everything else is non-blocking
  sockets, worked when the machine looks at the link, and, once a
  machine asks the link to announce its frames, by the link's I/O
  thread as they become ready (#192 PR 2).

### 2026-11-25 · A name server on `--net user`

Eelco wanted names on trylobite's network. Like slirp's 10.0.2.3, the
link now plays a name server at 10.0.0.3.

- **Answers come from the host's resolver** (`ToSocketAddrs`), not from
  forwarding the query to a DNS server: that honours the host's hosts
  file and works wherever the host resolves, with no server address to
  find per platform. Each lookup runs on a thread; the answer goes back
  when the machine next looks at the link, or at once where the link
  has an I/O thread, which the lookup's thread wakes (#192 PR 2).
- **A records only.** Any other type gets an empty answer, a failed
  lookup gets NXDOMAIN. The answer echoes the question and uses a
  compression pointer to it, TTL 60.
- **10.0.0.3, not the gateway,** so the name server is a separate
  setting in trylobite, as on a real network.

### 2026-11-26 · Rust's `alloc` crate through `detrytus ll`

Eelco wanted a heap for Rust programs on trylobite. The allocator
itself is the runtime's business (trylobite's, over a kernel call);
what the translator needed was the IR `alloc` brings in:

- **Overflow-reporting arithmetic of up to 32 bits**: `umul` (the
  product as `mul` wraps it, overflow when `b > mask / a`), `uadd` and
  `usub` (already there), `sadd` and `ssub` (the signed sum fits a
  word; overflow when it is out of range). `RawVec` checks its sizes
  with them. `smul` and wider types can come when something needs them.
- **`bitreverse` and `bswap` of up to 32 bits,** a piece at a time
  (alloc's formatting reverses a 3-bit field).
- **The allocator shim's marker is a no-op.** rustc defines
  `__rust_alloc` and the rest in the crate with the
  `#[global_allocator]`, and calls `__rust_no_alloc_shim_is_unstable_v2`,
  which its linker would add, to make sure the shim is linked. Taking
  the call as nothing is what that function does.
- **Constants: a number as a pointer in data** (`inttoptr (i32 1 to
  ptr)`, the dangling pointer of an empty slice in a static), and an
  address plus or minus a number.
- **A runtime's `i32` results are held unsigned.** `bare.s`'s `memcmp`
  returned a negative difference as it was; core's sort tests the sign
  with `lshr 31`, read garbage and indexed off the slice. It now adds
  2^32, as every `i32` is held, and docs/rust.md says so for any
  runtime function.
- **The test is a bump allocator in a static array**
  (`rust/tc/tests/ll/alloc.rs`), which the bare machine needs no heap
  for; `regenerate.sh` builds `alloc` too and prunes it with core.

### 2026-11-26 · RAM of any size, and a register that says how much

Eelco wanted the amount of memory to be arbitrary. The ISA never capped
it: a physical page number is 18 trits, so every positive page up to
193,710,244, the top of the address space, may be RAM. Two things made
it look fixed:

- **Nothing told software the size,** so trylobite built `RAM_PAGES`
  into each kernel and the emulator had to be run with the same count.
  The power page now has a read-only **RAM size** register at −39363,
  next to power off: a fixed platform register, as a real board's
  memory controller or firmware table would say it, rather than having
  the kernel probe for access faults, which would also read device
  pages' side effects into a scan.
- **`--ram-pages` took any number.** It now refuses counts outside
  1..=193,710,244 rather than building a machine whose top pages no
  page number can name.

The emulator's RAM was already sparse (a page is allocated on first
write), so a machine of millions of pages costs only the pages used. A
conformance case maps a root-level superpage to page 3 × 3¹⁶ + 5 to
show the far end of RAM is reachable through paging.

### 2026-11-26 · A faster interpreter, same machine

Eelco asked what could be done about emulator speed. Hardware
virtualisation cannot help: no host runs balanced ternary, so every
instruction is interpreted. A profile of trylobite sorting 10,000
lines (814M steps, 249 s) showed about 3,600 host instructions per
emulated one, most of it bookkeeping rather than the instruction:

- **The trit helpers were not inlined,** so `pow3(n)` ran as a loop and
  every field split was a division by a number the compiler could not
  see. `#[inline]` on `trits.rs` lets the constants fold.
- **SipHash on every access.** Physical pages, the decode caches, the
  MMU's checks and the CSRs are `HashMap`s keyed by integers the
  machine itself makes; no attacker picks them, so collision resistance
  bought nothing. `fastmap.rs` is FxHash's multiply-and-rotate, written
  out because the core has no dependencies.
- **A word read looked its page up three times,** once per tryte. An
  aligned word never straddles a page, so one lookup serves all three.
- **The MMU's map of checks passed** is now a 1,024-entry direct-mapped
  cache that `fence.vm` empties by bumping a generation; a miss falls
  back to the TLB, so a collision costs time, never correctness.

Together: 90 s for the same run, with the same output and step count,
and nothing about the machine changed. The larger steps (a dispatch
loop that runs a hart many instructions at a time, predecoded blocks,
and a JIT) change the core's structure and are planned separately.

### 2026-11-26 · A fast loop between deadlines

The first step towards decoded blocks and a JIT. `Machine::run` runs a
lone running hart in a tight loop for as long as a round's bookkeeping
would change nothing: no device due to finish or be looked at
(`Bus::next_event`), no hot-plug change due, and no access to a device
page since the loop began. Each iteration is still one round, one tick
and one instruction, so step counts and timing are unchanged. Any
access to a device page ends the loop, since it may raise a line,
start a hart or begin a transfer. The binary floating point
coprocessor is the exception: it only computes for the hart using it,
and Rust programs touch it every hundred or so instructions.

`take_interrupt` also checks first whether anything could be pending
(a stored ip trit, the timer due, a line raised) before building ip
trit by trit, which it did on every step. Together: 90 s to 59 s on the
sort benchmark, same output and step count. Most of what is left is
per instruction: fetch, translation and decode, which decoded blocks
remove.

### 2026-11-26 · Decoded code, kept until it is written

Each hart keeps the instructions it has decoded, by physical address,
and the virtual page it last fetched from with how that page
translated. A fetch on that page reads the decoded instruction from an
array: no translation, no bus access, no decode lookup. The page's
translation holds while the ring, `ptbr` and the MMU's generation
(bumped by `fence.vm`) are unchanged, which is exactly as long as the
MMU would give the same answer, since its TLB never evicts on its own.

Code that changes must not run stale. The bus keeps a bit per word that
any hart has decoded; a store, a tryte poke, a block read or a network
delivery over one of those words counts a code write, and every hart
drops its whole cache before its next fetch. The spec only promises a
new instruction after `fence.i`; seeing it at once is stricter and
simpler. Dropping everything is coarse, but code is rarely written
(a program being loaded), and data stores that share a page with code
do not count, being word-exact. Faults are never cached.

Sort benchmark: 59 s to 35 s, same output and step count. This is the
front end a JIT would compile from: a JIT turns these decoded runs into
host code, and drops them by the same rule.

### 2026-11-26 · A JIT on Cranelift

Eelco chose Cranelift over an emitter of our own: he works on Apple
Silicon but did not want Intel left behind, and Cranelift gives arm64
and x86-64 from one code generator, with `cranelift-native` picking up
the CPU's features at run time. The host family itself is fixed when
detrytus is built. To keep the core free of dependencies, the JIT is its
own crate (`rust/jit`) behind a trait the core names
(`accel::Accelerator`); the CLI attaches it, `--no-jit` leaves it off,
and the debugger never uses it. Cranelift needs Rust 1.97, so the CLI
does too; the core alone still builds with 1.88.

**Exactness first.** Compiled code must match the interpreter step for
step, so the machine only offers it rounds inside the fast loop (one
hart, no device due) and no more than `Hart::quiet_steps`, the steps
before the timer could interrupt. Compiled code counts the instructions
it runs and stops at that budget. Loads and stores call back into the
core, which refuses devices (the floating point coprocessor aside) and
anything that would trap; atomics and system instructions are never
compiled. A refusal returns before that instruction and the interpreter
runs it, trap and all. `rust/jit/tests/same.rs` runs the examples, a
loop and self-modifying code both ways and compares output, exit, step
count and registers; the sort benchmark and trylobite's tests match too.

**What is compiled.** Starting from a hot pc, everything reachable
without leaving the page (fall-throughs and branch and jump targets) is
one Cranelift function, so loops run without returning. Code is
compiled after it has been asked for 1,000 times: compiling costs
around a millisecond a function, which short runs, such as the test
suite, would otherwise pay for nothing. Integer arithmetic, compares,
selects and branches are inline; other register-only instructions call
the interpreter's own code for them. Everything compiled is dropped when
a store hits decoded code, by the same rule as the decode cache.

Sort benchmark: 35 s to 22 s, same output and step count. The next gain
is loads and stores inline (a translation cache compiled code can read,
pointing straight at RAM), since every one is a call today.

### 2026-11-26 · Loads and stores in compiled code

Compiled code now loads and stores RAM itself instead of calling back
into the core for every access.

**A page table of its own.** The JIT keeps a small direct-mapped table
from virtual page number to the host memory behind the RAM page
(`Bus::ram_page`, a pointer to the page's centre tryte). Compiled code
splits the address into page and offset (a multiply by a magic
constant, no division), checks the slot's page number, and for a word
that the address is aligned; a hit reads or writes the trytes in place.
A miss calls the core as before, and a successful access then fills the
slot (`Hart::jit_page`), so the table only ever holds translations the
hart's own MMU has just made.

**When a page stops being valid.** A slot is only good while the
hart's translations are unchanged: the same hart, ring, `ptbr`, SUA and
MMU generation (bumped by `fence.vm`). Compiled code runs none of the
instructions that change those. A store slot also needs a page with no
decoded code (else the store must drop decoded code) and no
reservation held by another hart (else the store must break it). All
of this is `MemoryView` (`Hart::jit_view`); the JIT compares it before
each call and keeps tables for the last four views, since a kernel and
its programs alternate. Pages are never freed, so a pointer stays
good as long as the bus.

**More arithmetic inline.** Multiply takes the product modulo 3^27
without 128-bit arithmetic: a quotient estimated in floating point is
within one of the true one, the remainder computed modulo 2^64 with it
is exact, and one correction step finishes it. Divide, remainder and
the binary `band`/`bor`/`bxor` are inline too. `tlut` in the core no
longer divides by a variable power of 3 for each trit, which helps the
interpreter as well; compiled code spreads each `tlut`'s table over
pairs of 3-trit groups once (`alu::TlutGroups`, 729 bytes) and applies
it in 9 lookups instead of 27 (Rust programs use it for every binary
operation).

Sort benchmark: 22 s to about 10.5 s, same output and step count. A
profile now shows the 9% of steps still interpreted (mostly the
kernel's trap entry and exit, `csrrw` and `tret`) as the largest cost;
interpreting one step after such an instruction instead of eight made
no difference.

### 2026-11-26 · The kernel's trap path in compiled code

CSR accesses, `tret` and the atomics (the kernel lock's `lr`, `sc` and
`amoswap`) are compiled now instead of ending a block, which sent the
next eight steps to the interpreter. They are a class of their own,
`Class::System`: compiled code calls `Hart::jit_system`, which runs the
interpreter's own code for the instruction and then ends the run, as
such an instruction may change what bounded it (interrupt enables, the
timer, the ring, `ptbr`, reservations).

Two things keep it exact. A refusal must change nothing, so
`jit_system` first checks every way the instruction could trap (a CSR
the ring may not read or may not write, a misaligned or untranslatable
address, anything but RAM) and only then runs it; reading `entropy`
advances its stream, so the read must not happen before a write that
traps. And the clock and counters a CSR reads are the ones the machine
would have set for that step: compiled code passes how many
instructions ran before it in the run, and `time`, `cycle` and
`instret` are adjusted for the one read.

Steps still interpreted on the sort benchmark: 9% to under 4%, mostly
trap entry now (`sys` and interrupts). Sort benchmark: about 10.5 s to
about 9.3 s, same output and step count.

### 2026-11-26 · Signed pointers in `detrytus ll`, behind a switch

A Rust pointer was an unsigned 32-bit number, so nothing below address
0 could be one, and a kernel lives there (trylobite's code runs near
−68 900, its device pages from −9 to −1 pages). With
`--signed-pointers`, pointers are signed 32-bit addresses: the address
in a register, its two's complement in memory and in integers,
converted where a pointer is loaded, stored or cast (docs/rust.md,
Pointers). It is the first step of porting trylobite's kernel to Rust.

Two other ways were weighed. Moving the kernel and its direct map
above 0 and below 2³² keeps `ll` as it was but abandons the balanced
layout. Pointers a whole word wide reach every address but make
`usize` wider than 32 bits, which every Rust program would pay for.

It is a switch, not the default, because it costs: trylobite's sort
benchmark, which loads pointers all the time, took 12.6% more steps
with the conversions inline, and still 10% (810 to 892 million) with
them inside pointer-only load and store helpers and a branch instead
of a wrap. A program running above 0 gains nothing for that, so only
the kernel pays it; without the switch the output is unchanged
(trylobite's disk image is byte for byte the same).

### 2026-11-26 · Words and the machine's instructions for a kernel in Rust

The second step towards trylobite's kernel in Rust. A kernel moves
ternary words, which no Rust type holds, and runs instructions Rust
cannot name. `detrytus ll` now turns calls to `detrytus.*` into those
instructions in place: `lw`, `sw`, `csrr`, `csrw`, `tex`, `tins`,
`fence.vm` and `wfi` (docs/rust.md, Words and the machine). Two
options go with them: `--root NAME`, since a kernel has entry points
but no `main`, and `--sections CODE,DATA`, since its data lives in a
page of its own.

A word is an `i64` on the Rust side, not a type of its own. Every word's
value fits an `i64` exactly, so Rust's arithmetic and comparisons are
right on it, and a word stored in a Rust struct survives `memcpy`. A
word held as its own 32-bit "opaque" type would not: LLVM moves such a
value through memory as 4 bytes, and a ternary word is not 4 bytes. The
cost is the conversion at each builtin, a few instructions, and 64-bit
arithmetic where Rust computes on words; the kernel mostly passes them
along. The `i64` is wrapped in a `Word` type in trylobite, not here.


### 2026-11-27 · A switch on a wide integer

trylobite's kernel holds a word as an `i64` in Rust, and LLVM turns
comparisons of one against a few constants (`state == ST_EXITED ||
state == ST_ZOMBIE`) into a `switch` on `i64`, or on `i63` once it knows
the sign bit. `ll` took only a single-word switch and refused these, so
the kernel had to narrow every such word by hand first. A wide switch
now tests each case limb by limb and moves on to the next case at the
first limb that differs. Programs that never had one translate as
before.


### 2026-11-27 · lw32: a small word without the split

A word comes into Rust as an `i64`: `lw`, then `band`, `sub`, `div` and
`band` to split it into limbs, and every comparison after it looks at
both limbs. trylobite's scheduler reads each process's state, a small
number, on every switch, and that walk made a shell pipeline benchmark
take a fifth more steps than the assembly it replaced. `lw32(p) -> i32`
reads a word known to fit an `i32` as its low limb only: `lw` and one
`band`, and one-limb comparisons after it. A word that does not fit
comes back cut to its low 32 bits, as `trunc` would.

### 2026-11-28 · A boot ROM that loads an image from the disk

Until now the emulator put a program's image straight into memory, so
an operating system on a disk still needed its kernel as a file beside
it. With a disk and no program, `run` and `debug` now put a boot ROM in
the boot page, which loads the image a boot record names and jumps to
it, as a PC's firmware reads a boot sector or a RISC-V board's ROM
loads its first stage into RAM.

- **The record lives in block 0, words 3 to 8.** A disk has no other
  place everyone agrees on, and block 0 is where a filesystem keeps its
  header too, so the record takes six words that trylobite's filesystem
  header leaves unused (it uses words 0 to 2 and the map after word 8)
  rather than a block of its own, which would have shifted every
  filesystem's block numbers. Rejected: the last block of the disk
  (moves when the disk grows) and a list of pages in a block of its own
  (more than an image of consecutive pages needs; the scatter list
  already lets the ROM put each block where it wants).
- **The image is consecutive blocks into consecutive RAM pages, with
  one command.** The block device's unit is a page, so an image is just
  pages, and one command is one wait. The ROM cannot write the boot
  page, which is read and execute only, so the image lives in RAM and
  page 0 stays the ROM's; a system that keeps firmware at address 0
  moves it into RAM and leaves a jump at 0 for when its image is loaded
  as a file (trylobite does).
- **The ROM is assembly the command assembles at start**, from
  `rust/cli/src/boot.s` built in, not trytes in the core: the core stays
  a machine that runs whatever page 0 holds, and the ROM is readable
  and changed like any other program. It polls rather than take an
  interrupt, so it leaves the machine as reset did.
- **Loading a program file stays.** It is quicker for tests and for
  programs without a disk, and nothing about it changed.

### 2026-11-28 · A real-time clock in the power page

The machine knew only `time`, steps since reset, so an operating system
could say how long it had been up but not what time it was. The clock
is two read-only registers next to RAM size: Unix seconds and the
microseconds past them.

- **Unix time, not a calendar.** A PC's RTC gives fields (year, month,
  hour) in BCD and leaves time zones to whoever set it; RISC-V's
  goldfish RTC and most modern ones give one count since an epoch. A
  count is all software needs, is the same everywhere, and needs no
  rules about months in hardware. 27 trits of seconds last until the
  year 122,000; microseconds would not fit one word past 2090, so they
  are a second register.
- **Reading the seconds latches the microseconds**, per hart, so a pair
  is one moment without a retry loop. Rejected: one register in
  milliseconds (fits, but only until 2090) and a seqlock-style "read
  until it repeats" rule (every reader has to get it right).
- **Host time by default, a fixed clock on request.** A real clock is
  what a person running the machine expects from `date`. Tests need the
  same output every run, so `--clock SECONDS` drives the clock from
  `time` instead, a microsecond a tick, the rate the live console
  already paces idle time at. The core keeps no other host state; only
  a program that reads the clock sees the difference.
- **Read-only.** Setting the time is an offset the operating system
  keeps; writes to the registers are ignored, like RAM size. A battery
  and a settable clock belong to real hardware.

### 2026-11-28 · A roomier default RAM

- **`detrytus run` and `detrytus debug` give 59,049 pages (3¹⁰) unless
  `--ram-pages` says otherwise**, up from 729. Pages cost host memory
  only once written, so the bigger default costs nothing until a program
  uses it, and trylobite's kernel touches no free page at boot. 3¹⁰ sits
  under trylobite's direct map (101,695 pages) and holds about eighteen
  full-size heaps, so a Rust program sorting thousands of lines no
  longer runs out at the default. Rejected: the largest RAM the platform
  allows (an operating system that maps only part of it reports less
  than the machine has) and 6,561 (the size `make run` already used,
  still tight for several large programs at once).

### 2026-11-28 · The console's size, as two registers

Eelco asked for the console to report its size (trylobite's vi and the
shell's Tab list assumed 24 by 80). Two read-only registers in the
console page, rows (−19677) and columns (−19674), 0 when unknown.

- **A register, not an escape sequence.** A program could ask the
  terminal (`ESC [ 18 t`, or `ESC [ 6 n` from the far corner), but the
  answer arrives as input, mixed with keys, and never arrives when
  input is a file, as in every test. virtio-console has the same two
  numbers in its configuration space; this is that.
- **Polled from the host with `stty size`,** at the start and every
  500 ms, on a thread: no libc dependency for `TIOCGWINSZ`/`SIGWINCH`,
  and stty is already how the live console sets raw mode.
- **No interrupt on a change.** Programs read the size when they draw;
  a resize interrupt can come later if something needs one.
- **Deterministic by default:** 0 by 0 without a terminal;
  `--console-size ROWSxCOLUMNS` for tests. The debugger does not take
  it (yet).

### 2026-11-28 · A monotonic clock in the power page

trylobite wanted a std-shaped `Instant`: a clock for intervals that
NTP stepping the time of day does not move. `time` is monotonic but
counts steps, so how many a second depends on the emulator's speed and
on whether the machine is idle. The real-time clock is real time but
follows the host's, which can be set back. Two read-only registers
after the real-time clock's, −39354 and −39351: whole seconds since the
machine started and the nanoseconds past them.

- **A device, not kernel arithmetic.** A kernel could clamp the
  real-time clock so it never goes back, but a host clock set back an
  hour would then freeze intervals for an hour. Real machines have a
  counter for this (a TSC, an HPET, RISC-V's `time` at a known rate);
  here the host's `Instant` is that counter.
- **Seconds and latched nanoseconds**, the real-time clock's shape:
  nanoseconds since start in one word would last only about an hour
  (27 trits hold 3.8·10¹²). Nanoseconds rather than microseconds
  because a step takes a few of them and Rust's `Instant` counts them.
- **`--clock` drives it from `time` too**, a microsecond a tick, so a
  deterministic run stays deterministic.

### 2026-11-28 · DHCP and port forwarding on `--net user`

trylobite gained a DHCP client and a remote shell (bin/dhcp, bin/telnetd),
and `--net user` needed both ends of them.

- **The gateway is the DHCP server**, as slirp's is, leasing one fixed
  address, 10.0.0.15/24, with itself as router and 10.0.0.3 as name
  server. One machine sits on the link, so there is nothing to pool;
  an address other than the default 10.0.0.2 shows the lease took.
  Answers go to everyone (the broadcast flag's way), which every client
  takes and which needs no ARP for an address the machine does not have
  yet. Broadcast IPv4 frames are otherwise dropped, so a broadcast ping
  never reaches the host's ping socket.
- **`--forward HOST:GUEST`** rather than slirp's `hostfwd=` inside
  `--net`: a flag of its own, repeatable, and only with `--net user`.
  It listens on 127.0.0.1 only: the remote shell has no password, so
  the host's other machines should not reach it. The link plays the
  connecting side, with the same flow as an outgoing connection
  (`active` marks the SYN as ours), from gateway ports 32,768 up.

### 2026-11-28 · The entropy CSR reads the host's random source

trylobite's ssh makes key-exchange keys and host keys, which need
randomness no one can predict. The CSR read Mersenne Twister seeded
from 32 bits of the process id, which anyone can recover from a few
outputs, or guess.

- **By default each read is a word from `/dev/urandom`**, 27 trits with
  every value equally likely (43 random bits, tried again when they
  come to 3^27 or more), so software can take whole bits from it by
  rejection too. A word rather than bits because the CSR is a word;
  the kernel turns words into bytes.
- **`run --seed N` keeps the old stream**, for a run that has to repeat
  (a replayed test); `debug` keeps its fixed seed. Rejected: a new
  device page for randomness, since the CSR already says "fresh random
  trits from a hardware source", only the source was wrong.
- `/dev/urandom` is Unix's (Linux, macOS, the BSDs); the core keeps no
  dependencies, so no `getrandom` crate for other hosts.

### 2026-11-29 · Batches of rounds with harts waiting

The fast loop between deadlines (and with it the JIT) ran only while a
single hart was started. trylobite parks its idle harts in `wfi`, so with
`--harts 3` nearly every round had one hart stepping and two waiting,
yet every round went through `round`: a login test took 62.5 s against
5.3 s on one hart, and the JIT made no difference (on a 195 million
step run, 26.8 s with it and 26.9 s without).

A batch now runs whenever exactly one running hart is not waiting and
every other one waits with nothing to wake it (`lone_runner`). A hart
that cannot wake sits a round out, so leaving it out changes nothing,
provided the batch stops at the first round in which one could wake:

- **Its timer** bounds the batch, as `Bus::next_event` and hot-plug
  changes already did.
- **A doorbell or a device line** can only change through a device
  access, which already ends the batch. But a hart numbered after the
  runner sees that change in the same round, so the batch finishes its
  last round as `run_harts` would (`run_hart` for each hart after the
  runner, then `end_round`), rather than leaving it to the next.
- **A hart watching a reservation (`wrs`) means no batch.** An ordinary
  store can wake it, and stores do not end a batch. Rejected: checking
  the reservation after every step and keeping compiled code out while
  anyone watches, more code in the hot loop for a case trylobite only
  meets while harts contend for a lock. (Reversed: that case turned out
  to be most rounds; see "Batches with harts waiting in `wrs`", below.
  Stores that break a reservation now end a batch.)
- **A waiting hart may hold a reservation** (`lr`, then `wfi`): the
  runner's stores break it, interpreted or compiled, and its `sc` fails
  when it wakes. This needed a fix in the JIT, which keeps the pages it
  may store to directly per view of memory, a view that includes whether
  another hart holds a reservation: a page found after a store in the
  same call had broken one went into the table of the view the call
  began in, so when the hart reserved again, compiled stores skipped
  breaking it. Pages are now noted only while the view is still the
  call's. Rejected: no batch while a waiting hart holds a reservation,
  which would have hidden the bug, not fixed it.
- **The waiting harts' clocks** are set as `run_harts` leaves them: the
  last round's time for harts before the runner, the round before's for
  those after it when the runner stopped the machine.

`rust/cli/tests/lockstep.rs` holds batched runs, interpreted and
compiled, to single rounds (`Machine::step`, which never batches) at
many stopping points, one program per way of waking, and one stopped
every 2 to 24 rounds so stops fall where a batch ended; it also compares
`mip` and `sip` as a tool reads them. Each was seen to fail without its
part of the above. trylobite's login test with three
harts: 62.5 s to 5.1 s; one hart unchanged at 5.3 s.

### 2026-11-29 · Cheaper waits: a `wakeable` prefilter and a poll that needs a frame

Two exact speedups for harts that wait, found by profiling the
three-hart benchmark and an ssh login over `--net loop`. Neither changes
what any round does.

- **`Hart::wakeable` first asks `asleep`**: no external line, no
  doorbell, and every bank either enables nothing (`IE == 0`) or has
  nothing pending (`IP == 0` and `time < TIMECMP`). Then nothing can
  wake the hart and `pending` need not build ip trit by trit. The
  `IE == 0` clause is what makes it fire: ring +1's bank never has a
  timer compare set, so `TIMECMP` is 0 and its timer reads as due, which
  the first clause alone cannot rule out. The slow path stays as the
  answer whenever the prefilter does not fire, and a test holds the two
  equal over a grid of bank, line and time states. Three-hart benchmark:
  20% fewer host instructions.
- **`Bus::next_event` takes the poll round only if the link
  `may_receive`**, as `net_wake` already did. Polling an empty loopback
  queue does nothing, so an idle loopback link capped every batch at
  `POLL_ROUNDS` for no reason. NAT and UDP links return true and are
  unchanged. ssh with one hart: 16% fewer host instructions.

### 2026-11-30 · Batches with harts waiting in `wrs`

The entry above kept every round with a hart in `wrs` out of a batch,
as a case met only under lock contention. On trylobite's three-hart
benchmark it is the common one: of 468 million rounds, 138 million went
through a full `round` (most of the run's time), and 75 million of
those only because a hart waited in `wrs` for the kernel lock.

A watching hart now sits a batch out like any other waiting hart. It
can wake three ways, and each bounds or ends the batch:

- **Its deadline** joins its timer in `lone_runner`'s first wake-up
  time, so the batch's last round is the one before it.
- **A store that breaks its reservation** ends the batch after that
  instruction, which then finishes its round as `run_harts` would: a
  watcher after the runner wakes in that round, one before it in the
  next. The bus counts stores that broke another hart's reservation
  (`Bus::reservations_broken`), and `fast_rounds` compares it with the
  count it began with after each interpreted step and each compiled
  run, beside `touched_device`. Atomics write through the same path.
- **A block read or frame landing on its word** happens only in
  `advance`, in a round no batch runs (`next_event`).

Compiled code performs the store, then stops: `helper_store` sees the
count move, sets `Ctx::stop` and leaves the block after the store, so no
instruction runs in that call after a break. Compiled atomics already
ended the run. A compiled store never takes the inline path while
another hart holds a reservation (`Bus::ram_page` refuses store pages
then), so every store that could break one goes through the helper.
The cost: while any other hart holds a reservation, `view.reserved`
empties the runner's table of pages it may store to directly, so every
compiled store goes through `helper_store`. A per-page test in
`ram_page` is the follow-up if that shows hot.

- **A count, not a flag.** A flag cleared in `fast_rounds` goes stale
  when the JIT is driven on its own, as `jit/tests/same.rs` does.
- **Any other hart's reservation ends a batch**, not only a watcher's:
  a hart in `wfi` holding one costs a batch boundary, never a wrong
  round. Rejected: a second predicate for "breaks a watcher's", a
  second copy of the overlap rule to keep in step with the first.
- **Rejected: refusing the store** and leaving it to the interpreter,
  which a prototype showed exact too. Compiled code would have to know
  before the store whether it breaks a reservation, a second copy of
  the overlap rule; performing it and reading the count after needs
  none.

`rust/cli/tests/lockstep.rs` adds a program per way a watcher wakes
(plain stores before and after the runner, one store for watchers on
both sides, `amoswap` and `sc`, tryte stores inside and just outside
the word, a block read, deadlines from already past to a few rounds
on, the timer), a three-hart lock taken with `lr`, `wrs` and `sc`, and
stores stopped every 2 to 24 rounds; each asserts the run batched,
which each failed before this change. Snapshots now include whether the
bus still holds each hart's reservation.

### 2026-12-04 · A 54-trit time (ISA 0.13)

The timer interrupt stayed pending for good once `time` passed +H27
(#94). `time` was an `i64` that only grew, read through a wrap into
one word, and compared raw against a `timecmp` that software can only
write as a word. Past +H27 every value software could write was already
in the past, so a kernel that re-armed its tick in the handler spun
there, after about 44 days of idle time. Short runs and the test suites
never came near it.

Decided by the project owner, 2026-12-04:

- **`cycle`, `time` and `instret` are 54-trit counts, read as two
  words** (`cycleh`, `timeh`, `instreth`, read-only, ring -1; the value
  is `high x 3^27 + low`, as the split `mul` and `mulh` give a product). A
  high word of 0 is exactly the old value, so software that reads and
  compares `time` alone behaves as before at every tick.
- **The compare value is a pair, `timecmph` (index 9 of each bank) and
  `timecmp`**, compared as two integers: pending whenever
  `time >= timecmph x 3^27 + timecmp`. `timecmph` is 0 at reset, so a
  program that never learns of it keeps today's behaviour exactly,
  including today's failure (a low-only compare is always due past
  +H27): it gains the fix only by writing the pair, never loses
  anything.
- **`wrs rs1, rs2`**: the deadline is `rs2 x 3^27 + rs1`. `wrs rs1`
  keeps its encoding, since rs2 = r0 is the same bits as the old format
  I with rd zero.
- **The interrupt is a level recomputed every instruction**, so nothing
  is latched, and writing the pair is two instructions. The write
  protocol keeps the compare value from dipping: the largest word to
  `timecmp`, then `timecmph`, then the new `timecmp`, so it never goes
  below the smaller of old and new. In a handler (or with the timer
  disabled) either order will do.
- **Latitude**: a machine may count fewer than 54 trits but must stop
  rather than wrap, and a compare value beyond what it counts is never
  reached. The emulator is an `i64` that stops at `TIME_END` - 1 (3^39 - 1):
  every place that moves time forward goes through `privileged::advance`,
  which saturates, because a guest reaches the end at once by letting `wfi`
  skip to a compare just below it, and a clock that passed `TIME_END` would
  make a clamped compare of `TIME_END` due while `wrs` and `timer_deadline`
  call it unreachable. Found in review (the clock was not stopped at first).

How the emulator holds it. There was one comparison written out seven
times (`pending`, the wake prefilter, `timer_deadline`, the prefilter in
`take_interrupt`, quiet-time in `quiet_steps`, `can_wake`, and the idle
skip's `wrs` deadlines), which is how a wrap that only one copy knew
about got in. Now `privileged::reached(now, at)` is the comparison,
`timer_at(bank)` is a bank's compare value (the clamped wide pair) and
a `wrs` deadline is built with the same `wide`. Two things are easy to
get wrong: the compare is clamped to +-`TIME_END` so `quiet_steps`'
`timer_at - time - 1` cannot overflow, and `timer_deadline` leaves out
a compare the clock cannot reach, or a guest could aim the idle skip at
the end of the `i64`. A `wrs` deadline of `TIME_END` or beyond is
stored as no deadline, for the same reason. `csr_readable` repeats
`read_csr`'s list of computed CSRs (the JIT asks it whether a CSR read
may be compiled): a name missing there silently sends reads to the
interpreter, which the JIT test in `same.rs` catches by counting
compiled instructions. Per-step cost was measured before caching
anything: 80 million steps of a loop with the timer enabled, 1.94 s to
1.98 s interpreted and 0.13 s to 0.14 s compiled (laptop, release
build), so nothing is cached.

Rejected:

- **Latch on read** (reading `time` stores `timeh`): `time` is readable
  in ring -1, so a trap or a thread migration between the two reads
  leaves another context's latch, and the kernel cannot save a hidden
  one. High, low, high again needs no state.
- **A shadow `timecmph` committed by the low write**: a nested writer
  turns a harmless spurious interrupt into a wrong deadline.
- **`i128` or two words inside the emulator**: no benefit over a
  clamped `i64` with a stated limit.
- **Extending a one-word write to the nearest wide time** (what the
  issue's modular comparison amounts to): modular comparison again,
  with a 44-day horizon for any deadline.
- **A one-word `wrs` deadline with an implied high word**: a second
  rule for the same comparison.

Tests: `conformance/traps/time.toml` (a deadline set past +H27 is not
due at once and fires exactly at it; time and timeh across the step; a
low-only compare past +H27 still due; negative `timecmph`; `timecmph`
= 1 skipping `wfi`; the three-write sequence against low-then-high;
read-only and ring checks), two `wrs` cases in `harts/wrs.toml`,
`privileged.rs` unit tests (the prefilter grid extended with
`timecmph` and times around +H27), a compiled read of `timeh` across
+H27 in `jit/tests/same.rs`, and a lockstep program whose waiting
harts keep wide timers across +H27. Each was seen red against a
mutated predicate or deadline.

### 2026-12-04 · Binary loads and stores (ISA 0.14)

Memory stays a byte a tryte for code translated from LLVM IR (see
"Rust's `alloc` crate" and the helpers above), so every 32-bit integer
in memory is four trytes joined or split in software. Measured on
trylobite (detrytus 9fd91f6, local investigation notes), the
`ll$ld4`/`ll$st4` helpers and their call sites were 10 to 19.5% of all
steps across workloads, and about 30% of the file server's. The fused
`ll$ld8`/`ll$st8` (#96) saved a call per i64; the rest of the cost is
the joining itself, which only the machine can make cheaper (#97).

Decided by the project owner, 2026-12-04:

- **Three instructions beside the word loads and stores** (7.8):
  `bld` (−5, format I), `blds` (−6, I) and `bst` (−7, S), each moving
  a 32-bit value kept as 4 bytes, least significant first. Format and
  operand syntax match `lt` and `st`, so the assembler and
  disassembler need nothing new.
- **Two loads, one store.** `blds` takes the top byte as signed, for
  signed pointers (docs/rust.md, Pointers). `bst` stores `rs2` mod
  2^32, which is what `ll$st4` does for an unsigned value and `ll$stp`
  for a negative pointer, so one store serves both.
- **Any address.** Binary data sits at byte offsets of every residue
  mod 3; a rule that trapped on misalignment would leave the
  instruction no client.
- **All or nothing across a page.** Four trytes can span two pages,
  which no word does. Every tryte is translated and checked before any
  moves, so a fault leaves memory and `rd` unchanged, `tval` is the
  lowest failing tryte, and the instruction restarts whole.
- **No check that the trytes hold bytes.** A load sums `t_k * 256^k`
  whatever the trytes hold, as the helpers do, so switching the
  translator to the instructions changes no result.
- **Not atomic as a whole**: four tryte accesses, each single-copy
  atomic, as the helpers' four `lt` or `st` are. Rust's atomics go
  through `ll$lock` and do not depend on it.

Proposed with the spec and not yet confirmed: the mnemonics (`b` for
binary, as in `band` and `bsh`), and that trytes in MMIO are accessed
in ascending address order.

Rejected:

- **16-bit forms** (`ll$ld2`/`ll$st2`): two more opcodes for calls that
  were not measured to matter. They can be added later at −8 and −9.
- **Partial stores that restart**: simpler in hardware, but a restart
  would repeat the earlier trytes into MMIO, and the spec would have
  to say which trytes a fault left written.
- **Trapping on a page crossing**: the translator cannot know the
  address at compile time, so code could not use the instruction.
- **Trapping on a tryte outside 0..255**: a check and a cause number
  to catch reads of ternary data as bytes, which no measured program
  does, and a change to what translated programs do today.

This change is the specification and the opcode table only: the core
stops on the three as unsupported, compiled code hands them back to
the interpreter, which stops on them too. A second change carries them
out in the core and the JIT's fast path, adds conformance cases, and
switches the translator's helpers over.

Tests: `isa.rs` checks the opcodes, formats and syntax against `lt`
and `st` (seen red with `blds` moved to −8); `jit/tests/same.rs`
checks that the three stop as unsupported by name inside a hot block,
compiled and interpreted alike. `spec_sync` holds the table to the
spec.

### 2026-12-04 · Binary loads and stores carried out

The second half of #97: the core, the JIT and `detrytus ll` now use
`bld`, `blds` and `bst` as 0.14 specifies them.

- **Core.** `Hart::binary_span` translates and checks every tryte,
  lowest first, before any moves (`Bus::check` asks the region without
  touching a device), so a fault on the second page or past the end of
  RAM leaves memory and `rd` alone and names the lowest failing tryte.
  The join and split are pure functions in `alu.rs`.
- **JIT.** A binary access is `Class::Load(4)` / `Class::Store(4)`. The
  fast path reads or writes the 4 trytes in the host page when the
  page is known and the last tryte is in it too
  (`offset <= PAGE/2 - 3`); otherwise the helpers call
  `jit_binary_load` / `jit_binary_store`, which refuse anything but
  RAM, and a refusal goes back to the interpreter for the all or
  nothing rule. The helpers take the width as 4, or -4 for `blds`.
- **Translator.** A 4-byte load is `bld` (`blds` for a signed pointer)
  and a 4-byte store `bst`, straight to and from any register, so
  `ll$ld4`, `ll$st4`, `ll$ldp`, `ll$stp` and #96's `ll$ld8`/`ll$st8`
  are gone, with the `t1` pair contract in the allocator. A store of
  zero is one `bst zero` instead of four `st`. `ll$ld2` and `ll$st2`
  stay (16-bit forms were not taken).
- **Debugger.** A watchpoint sees the 4 trytes from the address.

Tests: conformance (`cpu/memory.toml`: every residue mod 3, signed and
unsigned, values past 2^32 and negative, trytes that are not bytes, a
span across two RAM pages, and stores and loads past the end of RAM;
`paging/faults.toml`: a second page unmapped for a store and a load, a
read-only first page, and a span across two mapped pages that land far
apart physically); `alu.rs` join and split; a hot loop in
`jit/tests/same.rs` across a page edge and into a fault, compiled
against interpreted; the translator's i64 test now checks for `bld` and
`bst`; a golden debugger session watching the last tryte. The
all-or-nothing cases went red with a store that wrote as it
translated, and the JIT test with each of: the top byte read from the
wrong place, the signed threshold at 129, the last byte not stored, and
no page bound on the fast path.

### 2026-12-04 · The machine in a web page (`rust/wasm`)

The detrytus site wanted trylobite bootable in the reader's browser.
The core already compiled for `wasm32-unknown-unknown` (it has no
dependencies), and booting trylobite to a shell and out takes 0.2 s
natively with or without the JIT, so the interpreter alone is fast
enough there. Two things in the core panic in a browser:
`std::time::Instant::now()` and `SystemTime::now()`.

- **A third clock source, `Source::Told`.** The host passes the Unix
  microseconds and the nanoseconds since boot with `Clock::tell`
  before each run; the clocks stand still within one. The monotonic
  value never goes back, whatever is told. `Clock::default()` no
  longer reads `Instant` on WebAssembly (`started` is an `Option`),
  so building a machine there does not panic. `Host` and `Ticks` are
  unchanged.
- **Entropy stays as it is.** The page seeds the existing seeded
  stream from `crypto.getRandomValues`; `Entropy::Host` (which opens
  `/dev/urandom`) is not used there. 32 bits of seed is fine for a
  demonstration and says so in `docs/wasm.md`.
- **No wasm-bindgen.** The module exports eight plain functions and
  imports nothing; bytes go through one input and one output buffer.
  That keeps the crate free of dependencies beyond the core and the
  assembler (for the boot ROM, `rust/cli/src/boot.s`, included as
  is), and the build free of tools beyond cargo.
- **The page keeps time and pacing.** `Session::run` runs a turn of up
  to a budget of steps with `run_until_stalled`, and ends early when
  the machine stalls or a paced skip covers a frame (16,667 ticks).
  The page runs idle turns once a frame and busy ones at once, the
  shape of `run --live`'s loop with frames for its 20 ms waits.
- **CI builds the module**, so a core change that reads the host's
  clock or files unguarded is caught there, not in a browser.

Not done: a network link in the page, and the JIT.

Later the same day, `boot` takes a hart count (1 to 729, as `--harts`;
out of range is an error, not `with_harts`' panic), so the site can
boot trylobite on three. The harts take turns on the one thread, as in
`run`. A step is a round of every running hart, so the page divides its
budget by the harts to keep a turn's length.

### 2026-12-04 · A live machine waits in real time only for what is real (#103)

A live run (`--live`, or `run` at a terminal) paced every idle skip at
a million ticks a second, the disk and the network device's sends
included. A send costs 100 + one round per octet and a block command
1,000 + 100 per block, so a guest with nothing else to do sent at about
an octet a microsecond: trylobite's httpd topped out at 1.1 MB/s with
the emulator at half a core (trylobite #189). Those latencies are in
rounds, the CPU's own clock, so that runs stay deterministic and a
kernel has a real wait to fill; turning them into real time when the
machine is idle was a slowdown of our own making, not a model of
anything. detrytus aims to be a machine without limits it does not need.

- **What takes real time.** A timer compare, a `wrs` deadline, a
  hot-plug change: what the program asked to wait for. The link's
  looks (every `POLL_ROUNDS`) when nothing of the machine's own is in
  flight: the outside world. Not a block command or a send finishing,
  nor the link's looks on the way to one. `Bus::net_wake` is now the
  link alone and `Bus::send_wake` the send.
- **Device latency stays as specified** in rounds. Making devices
  instant while live was the alternative; it would make live runs
  behave unlike `--input` ones and take away the overlap a kernel is
  built around. A real fixed timebase (time moving with real time while
  the CPU runs, too) would be the faithful end state for hardware that
  does not exist yet; not now.
- **A millisecond wait with a network link** (`LIVE_NET_WAIT`), the
  link's poll at the live rate, instead of 20 ms: an idle machine only
  wakes on a key, so a frame from the host waited up to 20 ms.

Measured on trylobite 8c2ab1b's httpd, a 1,476,822-byte file through
`--net user --forward --live` (fifth download): 1,124 KB/s at 52% CPU
before, 1,888 to 1,927 KB/s at 98 to 100% after, emulation-bound; 20
small requests in a row 33.8 ms each before, 16.3 ms after; an idle
machine 1% CPU before, 4% after (the millisecond waits). A first cut
that left the looks on the way to a send paced reached only 1,580 KB/s
at 74%: a 1,514-octet send crosses a poll round, and that stretch was
still real time. Looking at the link before every paced skip changed
nothing (it was always empty) and was left out.

The page (`rust/wasm`) paces through the same `run_until_stalled`, so
its disk waits stop taking real time too.

Tests (`cli/tests/pace.rs`): waiting for ten blocks or a full frame
under a pace shorter than either is never paced; with a link the
outside world may send on, the first pace comes after the send, not at
the poll round inside it. Each went red against the old skip, the last
also against a first cut that paced the poll rounds.


### 2026-12-05 · A frame is up to a page

trylobite's httpd (sgaduuw/trylobite#189) spends most of what is left
of each byte it serves on costs that come once a frame: the system
calls, the scheduler, a segment's TCP work. A frame of 1,514 octets
pays them about every 1,460 bytes. Eelco wants detrytus as limitless as
the ternary machine it imagines, and chose a page over a jumbo frame's
9,014: the interface's limit is RAM, not a wire.

- **`FRAME_MAX` is 19,683,** a page of trytes, one octet each, so the
  longest frame fills one page and a driver can give a page to each,
  which also suits handing pages over rather than copying them. Shorter
  frames work as before; a driver that gives smaller buffers gets
  longer frames dropped and counted, as the device always did.
  `NET_VERSION` stays 1: no register changed.
- **`--net user` says and takes an MSS of 19,629** (a frame less the
  Ethernet, IP and TCP headers), and its UDP and ping buffers hold a
  frame's worth. It sends what the machine's own MSS allows, so a
  machine asking for 1,460 still gets 1,460.
- **`--net udp` raises its socket buffers** to four frames each way.
  macOS refuses to send a datagram longer than the send buffer, 9,216
  octets by default (`net.inet.udp.maxdgram`); a host that refuses the
  larger buffer drops the longest frames, as a wire that could not
  carry them would.

- **`--net user` scales TCP windows** (RFC 7323), as 65,535 octets
  is three such segments in flight: a SYN with the window-scale option
  gets one back, shift 4, and the link holds up to 65,535 << 4 octets
  each way (`BUFFER`). A machine that does not ask gets no option and
  plain windows; a forwarded connection's SYN always asks, and scales
  only if the machine's SYN+ACK does too. A SYN's own window is never
  scaled.

Tests: `net::tests::two_udp_links_carry_frames_both_ways` sends a
page-long frame too, and fails without the larger buffers on macOS;
the device conformance cases and `examples/net.s` use the new
`FRAME_MAX`. `nat::tests::a_machine_that_scales_its_window_gets_scaled_windows`
and `..._does_not_scale_gets_plain_windows` check the options, the
window offered and what is sent before an ACK; each failed with the
machine's shift ignored, ours not applied, or windows left unscaled.

### 2026-12-05 · Block operations and binary loads (ISA 0.15)

Eleven instructions, for the loops that dominate serving a file.
Measured locally on trylobite 6b27bec (the ipd Rust port, Task 7) with
a profiling build of detrytus `feat/page-sized-frames` 7913bd5, and
httpd's `CHUNK` raised to 19,629 for page-sized writes, httpd spends
11.2 guest steps on each byte it serves (21.3 with the stock 2,187).
Most of them go to loops that a load/store machine runs a tryte or a
word at a time: the kernel's `memcpy` 2.92 steps a byte, `ip_tcopy`
0.82, the file server's `fs_sum` 1.69, `ip_sum` 0.96, ipd's header
`put_n`/`get_n` 0.20 (0.93 with small writes), and trap resume plus
`ktrap` 0.64 (2.2 with small writes). Each is a loop's overhead, not
its work, and only the machine can make it cheaper.

What each addition targets:

- **`tmove`** (−45): `memcpy`, `memmove` and `ip_tcopy`, a buffer
  copied in one instruction. **`tfill`** (−46) is the same mechanism
  for `memset`; `tfill rd, r0, rs2` clears a buffer.
- **`bsum`** (−49): `ip_sum`, the Internet checksum (RFC 1071) over
  bytes held a tryte each.
- **`wsum`** (−50): `fs_sum`, a checksum over words of trits, with
  `fs_sum`'s own definition, so the file server can adopt it without
  changing the checksums it stores.
- **`bldn`, `bldnh`, `bstn`, `bstnh`** (−16..−19): `put_n`/`get_n`,
  network-order fields read and written without a byte at a time.
- **`lwm`, `swm`** (−43, −44): the register save and restore of trap
  entry and resume, one instruction for a range of registers.

The first draft had seventeen. The project owner kept the eleven above,
the ones the profile measures, and deferred six until numbers show a
need: `tcmp` and `tscan` (`memcmp` and `memchr` barely appear in
trylobite), `madd` (nothing in trylobite multiplies and accumulates
much; it is a `mul` and an `add`), and the indexed `ltx`, `lwx`, `stx`,
`swx` (loops step a pointer once the compiler strength-reduces them,
so they would mostly save one `add`, for four opcodes and a store
form that takes its value from `rs3`). Opcode space was not the
reason: about 130 of the 243 major opcodes are free. Their opcodes
(24, −8, −9, −14, −15, −47, −48) stay free, so the eleven keep the
numbers the draft gave them.

The decisions in the spec:

- **Block operations restart, with operands that move.** Each one
  works in units (a tryte, a word for `wsum`, a byte pair for `bsum`)
  and writes its registers back as it goes (addresses past what is
  done, the count falling). It may stop between units, never inside
  one: for a pending interrupt within a bound the platform states (a
  page, 19,683 trytes, on the reference platform); on a page, access
  or misalignment fault or a load or store trigger, with the units
  before the failing one in visit order done and `tval` the failing
  address; and under single step, after some progress. The `tret` that
  returns runs it again from where it was, and it retires once, so
  `instret` counts it once. A kernel needs nothing special for them,
  and a program cannot tell an interrupted one from an uninterrupted
  one except by `cycle` and `time`. `rd`, `rs1` and `rs2` must be three
  different registers, so the progress written back never lands on
  another operand, and no register a block operation writes may be
  `r0`. The one register only read, the tryte of `tfill` in `rs1`, may
  be `r0`.
- **`tmove` is `memmove`**, its direction set by `d = wrap(rd − rs1)`
  alone: from the top when `d > 0` (only `rs2` falls), otherwise from
  the bottom (`rd` and `rs1` advance). Neither direction changes `d`,
  so a resumed `tmove` copies the same way and ends with the same
  registers as an uninterrupted one, and the rule is defined on the
  address ring. A first draft chose the direction from overlap and
  chose again on resume, which could end with different registers
  depending on when an interrupt came.
- **`bsum` folds to 16 bits** with the end-around carry and takes each
  tryte modulo 256, as `bst` stores it, so `rd` holds 0..65,535
  wherever it can stop. A byte pair is one unit, so a resumed `bsum`
  pairs bytes as an uninterrupted one would.
- **A count of zero or below does nothing.**
- **`wsum` is `rd = 2 × rd + w`** for each word, trylobite's `fs_sum`.
  The draft had `rd = rot(rd, 1) + w`; review found that a trit
  rotation's weights repeat every 27 words, so for small words (text,
  bytes) swapping two words 27 apart left the sum unchanged in every
  trial, where `2s + w` caught them all. Two is a unit modulo 3²⁷ with
  order 2 × 3²⁶, so no such period exists.
- **Network order is unsigned only.** What a header holds in network
  order is unsigned, so there is no signed form. Besides the 32-bit
  pair there is a 16-bit one (`bldnh`, `bstnh`).
- **`lwm` and `swm` are all or nothing**, as the binary loads are:
  every word is translated, checked and matched against the load or
  store triggers before any moves, and a fault names the lowest
  failing word in `tval`. A misaligned `rs1` traps with cause +2 and
  `tval = rs1` before anything moves. A range that includes `r0` gives
  it a word (0 stored, the load discarded), so `swm r-13, r13, (sp)`
  saves the whole register file in 27 words. `rd ≤ rs2`, or the
  instruction is illegal.

This change is the specification and the opcode table only, the shape
of 0.14's first half: the core stops on all eleven as unsupported, and
compiled code hands them back to the interpreter, which stops on them
too. `lwm` and `swm` use the atomics' `(rs1)` operand form. Decode
enforces the register rules, and the assembler now decodes every word
it encodes and refuses one decode would refuse, with decode's reason.
The register rules are on values the syntax letters cannot see, so
without that check the assembler emitted words that trapped at run
time, and panicked under `.compress`; older value rules (a `tlut` table
with trit 9 set, a CSR operand above 9 trits) were emitted the same way
and are refused now too. `spec_sync` now reads all of section 7, so the
7.14 table is held to the code too. A second change carries the
instructions out in the core, adds the JIT's fast paths and conformance
cases for their semantics, and switches trylobite over, with its
numbers.

Tests: `isa.rs` checks each row's opcode, format and syntax, that the
deferred opcodes stay free, that `lwm`/`swm` need `rd ≤ rs2`, and that
a block operation needs three different registers, none it writes
`r0`, with `tfill` taking `r0` as its tryte. `asm` round-trips every
new form through the assembler and disassembler and checks the forms
it refuses; `asm/tests/illegal_registers.rs` checks that illegal
register forms and the older value rules are refused, with and without
`.compress`. Conformance: `traps/illegal.toml` holds illegal register
forms as `.word`s that must trap illegal with the word in `mtval`, and
`asm/errors.toml` the assembler's refusals. `jit/tests/same.rs` checks
that all eleven stop as unsupported by name inside a hot block,
compiled and interpreted alike. `spec_sync` holds the 7.8 and 7.14
tables to the opcode table.

### 2026-12-05 · ISA 0.15 carried out

The second change of 0.15: the core and the JIT carry out all eleven
instructions as the spec has them. trylobite switches over in a change
of its own.

- **Network order.** `bldn`, `bldnh`, `bstn` and `bstnh` share the
  binary loads' all or nothing path, now generic over the trytes moved
  (`Hart::binary_span::<N>`); the join and split are `alu.rs`'s
  `network_join` and `network_split`.
- **`lwm` and `swm`** translate and check every word, lowest first,
  before any moves, and load the registers only once every word is
  read, so `lwm` may load its own base.
- **Block operations** are in `hart/block_ops.rs`, a child of
  `hart.rs` so it can translate and read registers as the rest of the
  hart does. A step does at most a page of trytes (a page of bytes
  less one for `bsum`, so its pairs stay whole; 6,561 words for
  `wsum`), the bound platform.md states, and then returns with pc on
  the instruction and its progress in the registers; the hart's
  `unfinished` flag keeps such a step from retiring, so `instret`
  counts the operation once, and single step traps on it with `tpc`
  the operation, as 7.14 says. A trap writes the progress up to the
  failing unit before it is taken. Within a step, a run of units in
  plain RAM, while the page holds no decoded code and no other hart
  holds a reservation (`Bus::ram_page`), is done straight on the
  page's memory: a memcpy where the two runs do not overlap in host
  memory, otherwise a tryte at a time in the operation's direction, so
  two virtual pages mapping one physical page copy exactly as the
  definition does. Anything else (a device, the boot page, decoded
  code, a debugger recording events, a pair across a page edge) goes a
  unit at a time through translation and the bus, as single loads and
  stores would. `bsum` adds a run's pairs and folds once at its end,
  which gives the value folding at every pair does: 0 only for an
  all-zero sum, otherwise the one in 1..65,535 congruent to it.
- **JIT.** The network forms are `Class::Load`/`Class::Store` of 4 or
  2 trytes, compiled inline like `bld`/`bst` with the bytes the other
  way round; the helpers take their width as 16 plus the trytes. The
  other six are a new `Class::Memory`: compiled code calls
  `Hart::jit_memory`, which translates and checks every page they
  would touch, refuses (changing nothing) where one traps, is not
  memory, or a block operation has more than one step's work, and
  otherwise runs the instruction whole through the same core code. A
  refusal hands the instruction to the interpreter, so compiled code
  never has to stop part-way, and one step is one instruction as the
  machine counts them. Like a store, it ends the block after a code
  write and the run after breaking another hart's reservation.

Speed, release build on the cloud container: copying 100,000 trytes a
thousand times takes 11,003 steps and 0.01 s with `tmove`, against
600,005,003 steps and 1.05 s compiled for a `lt`/`st` loop.

Tests: conformance `cpu/blocks.toml` (directions and the registers each
leaves, overlap both ways, page edges, counts of zero and below, a long
`tmove` retiring once, `tfill`'s tryte and `r0`, RFC 1071's checksum,
odd bytes, the start mod 2^32, trytes mod 256, pieces, `wsum`'s
wrap-around, a misaligned `wsum`); `traps/blocks.toml` (each operation
faulting part-way past the end of RAM with its progress, `tmove` from
the top faulting with nothing done, `bsum` leaving `rd` untouched before
its first pair, single step during and after a long `tmove`, and a timer
interrupt that stops one, which resumes and finishes);
`paging/blocks.toml` (a `tmove` that page-faults, is mapped by the
kernel and resumes); `cpu/memory.toml` (the network forms, across a
page and past RAM, and `lwm`/`swm`: `r0`, loading the base, misaligned,
all or nothing at the end of RAM). `jit/tests/same.rs` replaces the
unsupported test with a hot loop using all eleven, a long `tmove` left
to the interpreter and one that rewrites code already run, compiled
against interpreted. Seen red: `tmove`'s direction reversed, no step
bound, `bsum` not folding, `bsum` writing `rd` before its first pair,
every step retiring, and in the JIT the core skipping `tmove` or `lwm`
and `bstnh` storing its bytes low first.

### 2026-12-06 · Word builtins for trylobite's numeric types

trylobite's coming `Word` type (in its `trynum` crate) computes on whole
ternary words, so `detrytus ll` gains the builtins it needs, each one
instruction in place: `wadd`, `wsub`, `wmul`, `wmulh`, `wdiv`, `wrem`,
`wcmp`, `wmin`, `wmax`, `tmin`, `tmax` and `wsh` (docs/rust.md, Words and
the machine). A result wraps as the machine's does, and `wdiv` and `wrem`
by zero give what the instruction gives instead of trapping (until
0.16, #134, made the instruction trap), because
they are the instruction and nothing more. `wcmp` returns its −1, 0 or
+1 as a canonical `i32` limb (−1 as 2^32 − 1), which costs a `band`
after the `cmp`; every other `i32` holds that form, so it stays.

What gets no builtin, and why:

- **No `B32` or `B64` builtins.** Their operations are LLVM's own
  `and`, `or`, `xor`, shifts and wrapping `add` and `mul` on `i32` and
  `i64`, which the translator already lowers to the binary operations
  (isa.md 7.6). If `trynum` finds a slow path, a builtin is added then.
- **No `DWord` builtins.** `trynum` builds `DWord` from two words,
  using `wadd`, `wmul`, `wmulh` and `wcmp`; `wmulh` exists so the
  54-trit product is exact. A wide builtin can follow if that proves
  slow.
- **No `Tryte` or `Trit` builtins.** `trynum` computes them in words
  and wraps to their range.

**A word stays one word between builtins.** Each builtin joins its
`i64` arguments into a word and splits its result back into limbs, so a
chain like `wadd(wadd(a, b), c)` paid a split (`band`, `bsh`, `band`)
and a join (`bxor`, `sub`, `mul`, `add`) between the two `add`s. The
translator now remembers, within a block, which word each split's pair
of limbs came from, and `join_word` given exactly that pair returns the
word; the split's own instructions then go unused and are removed. This
is sound because a register is written only while the instruction
making it is lowered, before it is bound to a value; only a phi's and a
select's registers are written again later, and no split makes those.
That would hold across blocks too, but the record is cleared at every
label, keeping it to one block because that rule is plainly sound. A word carried round a
loop through a phi is therefore still split and joined once a turn.

Steps, `detrytus run --no-jit`, IR loops: 1,000 `wadd`s, four chained
a turn for 250 turns, took 10,768 steps before and 6,514 after (−39.5%,
43 to 26 a turn); 1,000 turns of one `wadd` on the loop's accumulator
take 23,012 both before and after, as the phi forces the split.

Tests (rust/tc/tests/ll.rs): the `words` program checks every builtin's
value at the edges; `wcmp_returns_a_canonical_i32_limb`; `wsh` refuses
a count that is not an `i32` (an `i8` once shifted the wrong way) and
shifts by a count known only at run time; the chained
case emits one split only (seen red: six split instructions before the
change); a chain that wraps twice at the edges, a word through a phi, a
select and from another block, and an `i64` from plain `add` passed to
a builtin, all give the right value. Clearing the record at labels is
not load-bearing for these (a mutant without it still passes), for the
reason above.

### 2026-12-10 · A Relaxed one-tryte atomic load takes no lock (#115)

`detrytus ll` brackets every atomic operation with `ll$lock` and
`ll$unlock` (docs/rust.md, Atomics). A Relaxed (`monotonic` or
`unordered`) `load atomic i8` is now a plain `lt` instead. trystd gates
its library lock on a `THREADED` flag read on every allocation, free and
print; as an `AtomicBool` it cost +1.16% on trylobite's benchmark, the
lock round trips around each Relaxed load.

**Why it is sound.** Relaxed asks for atomicity and per-location
coherence. A single tryte is single-copy atomic (isa.md 5.5), and loads
from one address stay ordered (preserved program order, rule 1). The
loads that remain locked, and every store and read-modify-write, store
to the tryte at most once and only their final value: `expand_atomic`
computes in registers from the old value and makes one `Op::Store`, and
a one-tryte store is one `st`. A failed `cmpxchg` stores the old value
back, which is one store of a valid value. So the lock-free reader sees
the value from before a locked operation or after it. This relies on
single-tryte atomicity holding with harts running in parallel, which
isa.md promises and #114 must keep (a tryte store inside a packed host
word has to be an atomic update of that word).

**What keeps the lock, and why.**
- Stores, Relaxed ones included, and read-modify-writes: a plain store
  can fall between another hart's locked load and store and be lost.
- Anything wider than one tryte: several accesses, which can tear.
- Acquire and stronger. A Release store is ordered only by
  `ll$unlock`'s `amoswap.rl`, which the writer's data stores and flag
  store all precede, but not in order with each other; a lock-free
  `lt` plus `fence r, rw` could see the flag before the data. Rejected:
  that fence shortcut.

**Fences, found in review.** Granny's review found that with the load
outside the lock, a `fence` becoming nothing was no longer sound:
`while !READY.load(Relaxed) {} fence(Acquire); DATA` could read stale
data, and seq_cst store buffering was no longer excluded, under isa.md
5.5 (not on today's emulator, which runs harts one instruction at a time
with no store buffering, but with #114). Dax ruled the fix, checked by
hand against 5.5: an acquire, acq_rel or seq_cst fence between threads
becomes a bare `fence`, then `ll$lock` and `ll$unlock`. The `fence`
must come first: it orders the lock-free load before the lock's
`amoswap.aq`, and a load that saw a locked store makes the lock wait
for that store's unlock. A release fence stays nothing (every store
after it is locked, and its unlock orders all before it), and so does a
`syncscope("singlethread")` fence. One acquire fence costs 13 steps
(an IR loop of 1,000 Relaxed loads each followed by `fence acquire`:
12,017 steps without the fence, 25,017 with it). No runtime test can
fail on today's sequentially consistent emulator, so the proof is the
verification here; message passing with a fence and store-buffering
litmus runs belong in #114's acceptance tests.

**How.** The parser keeps every atomic operation's ordering (`Order`,
with `monotonic` and `unordered` both Relaxed) and whether its syncscope
is `singlethread` (`single`) on `Op::Atomic`; `expand_atomic` decides
both the lock-free load and the fences, so the decision stays in one
place. A bare fence is `Op::Fence`, lowered to `fence`.
The back end's `reuse` pass merges only loads of a global by name,
never one through a register, and clears what it holds at every label,
so a spin loop reloads on every turn; no pass hoists loads.

Steps, `detrytus run --no-jit`, an IR loop of 1,000 Relaxed `i8` loads:
24,017 before, 12,017 after (24 to 12 a turn, −50.0%).
trylobite's `make benchmark` (at c46fdaa, detrytus pinned to 9772609):
191,528,948 with `THREADED` a `static mut`; as a Relaxed `AtomicBool`,
193,753,202 before this change and 191,528,899 after (−1.15%), so the
flag costs nothing over the `static mut` any more.

Tests (rust/tc/tests/ll.rs): `a_relaxed_tryte_load_takes_no_lock`
(monotonic, unordered, with a `syncscope`; red before the change);
`other_atomics_keep_the_lock` (acquire and seq_cst `i8`, relaxed `i32`
and `i16`, and relaxed `i8` store, `atomicrmw` and `cmpxchg`; red under
mutants dropping the ordering or the type check);
`a_relaxed_spin_loop_sees_another_hart_set_the_flag` (hart −1, started
through `tests/ll/harts.s`, sets the flag after a delay while main spins;
with the load hoisted out of the loop by hand it runs to the step
limit); and the `atomics` program on 1 and 3 harts, which now also
makes a Relaxed `AtomicBool` load (its IR regenerated with Rust
1.100.1). For fences: `an_acquire_fence_orders_a_lock_free_relaxed_load`
(Granny's, red at aea6121) and `an_acquire_side_fence_is_a_fence_then_the_lock`
(a bare `fence` line before the lock and the unlock for acquire, acq_rel
and seq_cst; neither for release or `singlethread` fences), which fails
under mutants that drop the fence, drop the lock, put the fence after
the lock, ignore the syncscope or treat release as acquire.

### 2026-12-10 · An `i64` that fits a word stays one word (#112)

`detrytus ll` holds every `i64` as two 32-bit limbs, so a word from a
builtin was split into limbs and joined back at the next builtin, at
every block edge and phi. #112 measured limb code at 16.1% of
trylobite's boot steps, about half of it on values already known to fit
a word. Now an `i64` that provably fits a word, ±(3²⁷ − 1)/2 on every
path, is held as that word in one register (`V::Word`), and its limbs
are made only where something needs them (docs/rust.md, 64-bit integers
that fit a word).

**Which values.** `word::in_word` decides, once per function, on the IR
as lowered (after the parser's atomic and float expansions). The
sources are exhaustive: a word builtin's `i64` result, a `sext` or
`zext` from 32 bits or fewer, an in-range constant, and a phi, select or
freeze whose inputs all are, found by an optimistic fixed point so a
loop phi fed by a builtin stays a word. `undef`, `poison` and
`zeroinitializer` are not sources: the list is kept exhaustive, and a
phi with such an input keeps its limbs. Rejected as sources: `i64`
arithmetic, even of two
words, since `mul`, `shl` or `WORD_MAX + 1` leave the range and nothing
checks; loads, parameters and call results, since the ABI and memory
layout carry two limbs and any 64 bits. If in doubt, a value keeps its
limbs: that costs only the old code.

**One funnel.** Every consumer of an `i64`'s limbs (arithmetic,
compares, stores, call arguments, returns, aggregates, casts) already
went through `leaves_of`, so a `V::Word` gets its limbs there and
nowhere else. A builtin's word argument goes through `word_of`, which
takes a `V::Word`'s register as it is, makes an in-range constant with
one `li`, and joins anything else. Phis, selects and freezes of words
copy one register.

**Split once, where the value is defined.** `word::needs_limbs` finds
the words some use needs as limbs: every use except a `detrytus.`
builtin's argument, an input of a phi, select or freeze that is itself
a word, and an operand of a compare done on words (below; when unsure,
a use counts). Those are split right after
their definition, a phi at the start of its block, and the limbs are
kept for the whole function. A definition dominates its uses, so this
was no worse than the old eager split in the cases measured (a word
select whose arms and result each have limb uses of their own could
cost about three steps more, each being split where defined), and a
word that only moves is never split. The first version split in each
block that needed limbs,
cached for the block; Granny's review measured a word made before a
1,000-turn loop and added to inside it going from 12,027 steps to
16,022 (four a turn), and the ruling was to split at the definition.
The limbs stay right wherever the value is in scope: the only
registers written after they are bound are a select's (before its
binding) and a phi's (in the edge stubs into its block, which read all
their sources before writing and then enter the block, where the phi is
split again). `split_from`, for `join_word`, is still cleared at every
label. Its cost: a word made in a loop whose limbs are used only after
the loop is now split each turn instead of once after it (one `band` a
turn when only the low limb is used), still below the old eager split
in that case.

**What each value is.** A builtin's word is the register the
instruction wrote, the one the old code passed to `split_word`. A
`zext`'s word is its source register and a `sext`'s is that register
made signed. That is the `i64` the old limbs stood for because every
narrow integer is held unsigned, 0 to 2^N − 1. Granny's review found
one that was not: with `--signed-pointers`, a constant address used as
an integer (`ptrtoint` of a global, a constant expression) was its
signed address, so a `sext` of a negative one came out 2^32 too low.
`const_reg` now gives such a constant its 32 bits, as `ptrtoint` of a
register already did. That also fixes an older bug: a `zext` of such a
constant to `i64` gave the negative address instead of its 32 bits, A +
2^32, which is what LLVM means.

**Unsigned words.** A `zext`'s word is also its own low limb with a
zero high limb, which is how the old code held it. `word::unsigned`
finds those values, by the same optimistic fixed point as `in_word`
from `zext`s of 32 bits or fewer and constants 0 to 2^32 − 1, through
phis, selects and freezes; they are never split. Without it a `zext`,
or a phi of `zext`s, used by `i64` arithmetic paid a split it never
paid before (Granny measured a diamond of `zext`s in a 1,000-turn loop
at 18,516 steps before and 21,516 after the first version).

**Compares of words (#112 step 2).** An `icmp` of two words, or of a
word and a constant in the range, is one `cmp` (and the `tlut` that
makes its −1/0/+1 an `i1`), or one compare-and-branch when it is fused
into its branch, instead of comparing limbs. `word::word_compare`
decides, so the lowering and `needs_limbs` cannot disagree: a value used
only by such compares and by builtins is never split. A word's order is
the signed order of the `i64` it holds, so `eq`, `ne` and the signed
predicates map onto it directly. The unsigned predicates do only when
both sides are known not negative (`word::unsigned`, or a constant from
0 up), where the two orders agree; otherwise they compare limbs.
Rejected: deriving `i64`'s unsigned order on any two words (a negative
value is above every other, so it needs a sign test on each side, or a
bias the word cannot hold). Unsigned compares in Rust are mostly of
`usize` and `u64` values that come from `zext`s, which already take the
word path, and a compare on limbs is only the old code.

**Not changed.** `i64` arithmetic, calls, returns and memory are as
before, a word split where they meet it. A `switch` on an `i64` word
still compares limbs.

Tests (rust/tc/tests/ll.rs): `a_word_loaded_and_stored_again_is_never_split`
(`lw` in one block, `sw` in the next) and
`a_word_through_a_phi_reaches_a_builtin_as_one_register` count `band`,
`bsh`, `bxor` and `mul` in the function and were red before (5 and 10);
`a_word_used_twice_for_its_limbs_in_one_block_is_split_once` and
`a_word_made_before_a_loop_is_split_once_not_each_turn` (step counts no
higher than before #112; red at the per-block version and under a
mutant that finds no use needing limbs), `a_phi_of_zexts_is_never_split`
(red at the per-block version and with no unsigned words),
`a_word_split_in_two_blocks_gives_its_value_in_each` (a diamond),
Granny's `a_sext_of_a_constant_negative_address_is_that_address` and
`a_sext_of_a_selected_constant_negative_address_is_that_address` (red
before the `const_reg` fix),
`an_extension_held_as_a_word_is_the_i64_it_extends_to` (red under
mutants swapping the `sext` and `zext` forms),
`a_select_or_freeze_of_a_zext_is_unsigned_only_when_both_arms_are`,
`words_round_a_loop_through_phis_select_and_freeze` (two word phis
swapping each turn), and `values_that_can_leave_a_word_keep_their_limbs`
(Review Focus 1: `mul`, `shl`, `WORD_MAX + 1`, a load, a call result and
a phi with a wide input give the host's `i64`). For compares:
`a_compare_of_two_words_fused_into_a_branch_is_one_instruction` and
`an_unsigned_compare_of_zexts_is_one_word_compare` (one
compare-and-branch, no limbs; red before), and
`words_compare_eq_at_the_edges` and its nine siblings, and
`every_compare_of_unsigned_words_gives_the_hosts_answer` (every
predicate at ±WORD_MAX, ±1 and 0, word against word and against a
constant on either side, −1 also spelt 2^64 − 1, as a value and fused;
red under mutants that put unsigned
predicates on any word, or with a negative constant, on the word
path). word.rs unit tests pin the analyses and `word_compare`.

**Figures on trylobite.** trylobite 35f2012 built with detrytus main
7868542 and with this branch (91fd239), each binary installed into its
own root and first on `PATH`, `make clean` between builds. Boot to the
prompt (`run --no-jit --stats`, a fresh copy of disk.img each run, two
runs each, identical): 1,039,684 to 1,025,400 steps (−1.37%).
`make benchmark`: 191,528,899 to 183,438,505 (−4.22%). Kernel code
(tools/room.py): 56,894 to 51,500 trytes; fsd's section 97,708 to
96,379; ipd's 32,089 to 31,984. The issue's first comment gave three
figures from a cost model: about 14% of the boot saved by doing all limb
code in one word; 8.0% of the boot is limb code on values known to fit
(the steps it takes, not a saving); and about 2.5% saved by in-word
compares, casts and joins only. Steps 1 and 2 are that last part, so
the measured −1.37% is to be read against the 2.5% estimate.

Limb code by #112's tagging scripts (comment 2; at 91fd239 one anchor,
the phi move loop in `emit_stubs`, was updated to the new text; every
split goes through `split_word` and every join through `join_word`, so
the existing `split` and `join` tags cover splitting at the definition):
in the kernel during boot 237,177 to 207,147 steps (−30,030). Splits
44,368 to 33,331, joins 24,647 to 18,664, compare-branches on operands
known to fit 19,055 to 9,787, `sext` of narrow values 7,487 to 2,210.

fsd's own steps during boot rose, 317,099 to 326,123 (+2.85%). That is
the workload, not the code: with the kernel faster the boot takes two
fewer timer interrupts, and fsd serves more requests before the prompt
(`Store::set_word` called 232 to 290 times, `Windows::find` 330 to
339); the functions that cost more per call are byte-identical in both
builds, and at the before call counts fsd runs 1.27% cheaper. One real
regression: `fsd_main`, which runs once, takes 423 more steps
(11,359 to 11,782); the register allocator keeps one more value (an
aligned stack address) in a frame slot and reloads it at each use, 41
more `lw`.

What is left in the kernel's 207,147: splits after `detrytus.lw`
because a use needs limbs (29,203), `i64` compare-branches on values not
known to fit (28,013) and `add`s of them (25,694), mostly loop counters
such as `for fd in 0..NDESC` (`rk_desc_inherit` alone 10,269 of the
two); arguments passed to calls as limbs (28,618, of which a constant
`i64` argument to `Proc::retry_if` in a hot loop is 16,583); joins
before `detrytus.sw` of values made by `i64` arithmetic (18,268);
`add`s of two words whose result is not a word (7,979). These are
#112's steps 3 (loop counters) and 4 (adds, then division; division is
281 steps of the boot), and a third lever, words across calls.

### 2026-12-10 · The test start files reserve their stack as a section (#113)

A test program that outgrew the space between its start file's page 2
and its stack ran on, and its stack overwrote its data, so the results
were wrong and moved with the data's order (#109 chased one as a
128-bit translation bug). `tests/bare.s`, `bare_gp.s` and `ll/bare.s`
now hold the stack's top `STACK_RESERVE` trytes (6,561 for the first
two, a page for `ll`) as a section of zero words, ahead of `program`.
A program whose code and data reach it does not build: the assembler
refuses an address written twice, and the linker a section landing on
a taken one, and both now name the section that holds the address. One
place covers every test, whole-program and linked, with no check in
any run helper. The reserve is a floor, not a limit on stack depth:
a deeper stack still overwrites what is below.

Rejected: a check in each of the four run helpers (four copies, and
they only see the image after it is built), and an assertion directive
on an end symbol (the assembler has `.assert`, but the linked case has
no symbol the start file can compare, since text follows program).
Largest image ends measured at the change: 39,616 for the Trice tests
(window 72,171), 97,971 for the ll ones (window 157,464).

### 2026-12-10 · Register allocation in near-linear time, output unchanged (#122)

Coalescing was cubic in function size: after every merge it scanned
the whole move list again, and its `find` walked a chain of renames as
long as the function on a chain of phi joins. Translating 250 such
diamonds took 3.5 s (release), 1,000 took 281 s. Self-hosting means
`detrytus ll` meets ever larger functions, so the allocator now does
the same work in close to linear time on the shapes measured (phi
chains, and a main of 1,700 calls):

- **Every choice stays as it was.** Each round still takes the first
  acceptable move in list order, merges keep the register the copy
  kept as the class's name, Briggs counts what it counted, and colour
  finds the same partner, so the Trice compiler and the translator
  emit the same assembly, byte for byte. A move that can never be
  taken (one class, two fixed registers, a register no value may have,
  or interfering sides) leaves the list for good, since classes only
  merge and neighbours only grow; only moves Briggs refused are looked
  at again. They are looked at every round, though: a function with
  many refused moves ahead of the ones that can be taken still costs
  rounds times refused moves.
- **Classes are slots in a union-find**, numbered, each holding its
  neighbours' slots and a count of its busy ones. A merge moves the
  smaller neighbour set into the larger, whichever side that is, and
  Briggs needs only the busy neighbours the two share. Colour indexes
  moves and lines by register once.
- **A guard test compares two sizes**: translating a function twice
  as large may take at most 3x the CPU time (the test thread's, so
  waiting for a core does not count). No fixed time holds across
  machines; the ratio of CPU times does.

Rejected: George's test for merges into a large class, and naming a
merged class by its larger side, both cheaper but changing which
copies merge and so the output; counting the allocator's work for the
guard instead of timing it (exact, but a counter in the allocator
only for a test). After the change, 2,000 diamonds translate in 0.18 s
(constants) and 0.76 s (loaded); on the loaded chain, the lowering's
word analysis is then the larger cost.

### 2026-12-11 · The word analysis's fixed point in linear time, output unchanged (#127)

`word::closure`, which decides which `i64` values are words and which
are unsigned, removed the joins (phi, select, freeze) with an input
already gone in passes over all the joins. A chain whose one wide input
is at the head lost one join per pass: N passes of N joins. At 8,000
wide diamonds it was about 60% of the samples (release, 5.8 s); it now
does not show in the profile, and 1,000 to 16,000 diamonds grow with an
exponent of 1.05 to 1.11, where they grew with 1.3 to 1.7 and climbing.

- **A worklist, the same set.** It starts with the joins bad at the
  start (an input that is not marked, or a constant that does not fit)
  and, when a join goes, looks again only at the joins that read it.
  Each goes at most once. The start is still optimistic, for the same
  reason: a loop phi fed by a builtin stays marked. The greatest fixed
  point does not depend on the order of removal, so the assembly is
  byte for byte what it was: the translator's output for the repo's
  inputs and generated chains, every function's output during
  `cargo test` (1,293), and trylobite's build (67 assembly files, 64
  program images).
- **Computed once per function** (`in_word` and `unsigned` are each
  called once, when a function starts), so nothing there repeats.
- **The guard times the analysis alone.** Whole-function translation
  buries it in a debug build: wide diamond chains of 250 and 500 took
  0.47 s and 1.1 s and passed the 3x limit on the old closure too
  (2.3x). `a_chain_of_joins_twice_as_long_takes_about_twice_as_long`
  (word.rs) times `in_word` and `unsigned` on 2,000 and 4,000 chained
  freezes of a load: 4.2x on the old closure, about 1.9 to 2.25 now (median 2.05).

Not linear yet, and not this change: a wide chain still costs about
three times the constant one (2.4 s against 0.8 s at 8,000; allocator
graph building and string hashing), and a straight run of N freezes or
selects in one block is quadratic with or without the worklist (the
profile of 12,000 freezes is in `alloc::finish` and string compares;
1,000 selects take 5 s, not profiled).

### 2026-12-11 · A loop counter under a constant bound stays a word (#119)

A counter that a loop's top test bounds (`for i in 0..81`, lowered as
`icmp ult i64 %i, 81` into the body) held two limbs: its step is `i64`
arithmetic, which is never a word source, so every turn paid a limb
compare (`cmp`, `cmp`, three `add`s, a branch) and a limb add with a
mask. The guard is the proof, and it needs no induction. In the block
the unsigned compare against a constant `N` bounds, the value is below
`N` whatever it was before, so `add %i, K` with `K >= 0` is in range
when `N + K` fits (word.rs `guarded_adds`; docs/rust.md "64-bit
integers that fit a word"). It is a new source for both `in_word` and
`unsigned`, and the existing optimistic closure then marks the loop's
phi. The lowering gets a one-word path for an `i64` `add` that is a
word (`word_add`: `add`, or `addi` for a constant), and `needs_limbs`
stops splitting its operands. Not covered: signed bounds, a bound that
is not a constant, a loop that tests at the bottom, and a counter kept
in memory.

- **Nothing else moved.** The CLI corpus (143 files) is byte for byte
  what it was on 3c89920, and so is every function the `cargo test`
  suite translates (12 are new, the tests of this change). In
  trylobite's build (origin/main 064ff5d, 67 assembly files) the 64
  program images, `fsd-rust.s` and `ipd-rust.s` are identical, and only
  `kernel/trykern.s` differs, 713,597 bytes to 705,528: 18 of its 259
  functions changed. Fifteen of them hold a guarded counter
  (`rk_desc_inherit`, `names::find`, `mm::spawn`, `mm::env_len`,
  `procinfo::name`, `sys_getcred`, `desc::hand`, `jobs::descends`, and
  others). Three changed in register names
  alone, with the same instructions: `rk_fault`, `ipc::callers_in` and
  `rk_sys_reply`. The cause is below: it is not #119's.
- **Boot to the prompt**, `detrytus run --no-jit --stats`, a fresh copy
  of the disk, two runs of each build, each with its own detrytus:
  1,025,400 steps and 1,006,908, the same in both runs, 18,492 fewer
  (1.8%). The estimate in the issue was about 15,000, 8,000 of them in
  `rk_desc_inherit`. Per function (a trace of the boot, steps by
  address range): `rk_desc_inherit` 19,515 to 10,673 (8,842),
  `names::find` 5,248 to 3,096 (2,152), `mm::spawn` 21,969 to 19,899
  (2,070), `sys_getcred` 3,611 to 2,337 (1,274). The estimate counted
  the four named loops; the other 4,000 are the same shape in
  `procinfo::name` (about 1,320), `env_len` (about 1,080) and smaller
  ones, by the address ranges of the boot trace (the range of a
  function not called with `jal` is not exact). `rk_desc_inherit`
  runs a loop of 81 turns, whose test went from seven instructions
  (two `cmp`s, three `add`s, the branch and the constant) to two.
- **Three register-only changes: cause found, left alone.**
  `Lower::vregs` starts at 0 once per translation and never resets, so
  vreg names are unique across the module, and the allocator orders
  vregs by their names as strings (`alloc.rs`: the interference graph is
  a `BTreeMap<String, ...>`, simplify takes the first entry of it, and
  slots are numbered in that order). String order is not numeric order
  (`"%10000" < "%9980"`), so a function whose vreg range crosses a
  power of ten gets its vregs ordered differently, and simplify picks
  other colours. The branch emits fewer limb instructions in its 15
  guarded functions, so every later function starts at a lower vreg
  number: `callers_in` starts at 9,979 on the base and 9,824 here, and
  its 70 or so vregs cross 10,000 on the base only. On the base binary,
  forcing its start to 9,979 gives the old assembly exactly, and starts
  of 9,824, 0 and 100,000 give the new. With each function's start rounded up to a
  multiple of 10^6 in both builds, the three come out identical. The
  instructions and steps are the same, so the output rule for #119 is:
  unchanged up to vreg numbering outside guarded functions. This
  predates #119 and any change that moves vreg counts early in a module
  can do it again. It is not fixed here: resetting `vregs` per function
  would break `Lower::konst`, which is keyed by vreg name and relies on
  names being unique across the module. The fix is to order vregs
  numerically in the allocator, a byte-changing change of its own.
- **The guard check is linear (#119 review).** `guarded_adds` first
  looked for a dominating guard from each add, up the idom chain, for
  every guard on that name: cubic on a chain of guards that do not
  dominate (2.6 s at 1,000 diamonds). It now walks the dominator tree
  once, keeps the tightest bound per name in force, and each add is one
  lookup. The marked set is the same, and the output is byte for byte
  that of the first version on the corpus and on the whole kernel
  (`a_chain_of_guards_twice_as_long_takes_about_twice_as_long`).

### 2026-12-11 · A word travels in one register to a function only called directly (#123)

An `i64` passed to or returned from a function whose every use is a
direct call took two registers (limbs) even when it was a small
constant or an `i32` widened: the caller built both limbs, and a callee
that wanted the word (a `sw`, a 64-bit compare) joined them again, about
twelve instructions. The translation is of a whole program, so a
function that is not a root, not an alias's target, not varargs, never
has its address used and is only ever called with its own signature is
reached by those calls alone, and the convention for it is free to
change (`rust/tc/src/ll/lower/abi.rs`; docs/rust.md "Words across calls
to local functions"). Each `i64` parameter and result of such a function
gets one of three states, Unsigned, Word or Limbs, from an optimistic
worklist over the module that falls until stable (an argument is as
good as the caller knows it, a result as the worst `ret`). Word and
Unsigned take one register and seed the callee's word analysis; a call's
word result seeds the caller's. Roots are the convention boundary:
assembly may call only roots, and `memcpy`, `memmove`, `memset` and
`abort`, which the lowering calls by name, keep limbs. The rule is the
program's, not the linkage's (`module_locals` is not it: it only
renames a later crate's private names).

- **Nothing else moved.** Against e1dc2f2 every changed function either
  defines or calls a function with a word parameter or result, or
  differs only in which `s` or `t` register the allocator chose (the
  vreg-ordering cause of #119): kernel 98 of 244 changed (2 by register
  names alone, `console::putn` and `rk_sys_reply`), fsd 61 of 182, ipd
  25 of 72, the CLI corpus 476 of 795, all explained. Translated
  assembly in trylobite's build (origin/main 064ff5d): `trykern.s`
  705,528 bytes to 679,233 (20,929 lines to 19,879), `fsd-rust.s`
  1,095,091 to 1,086,982 (29,949 to 29,629), `ipd-rust.s` 305,558 to
  300,235 (9,301 to 9,085).
- **Boot to the prompt**, `detrytus run --no-jit --stats`, a fresh copy
  of the disk, two runs of each build with matched binaries (base
  e1dc2f2 on a disk built by it, 0e1adfd on its own), the same in both
  runs: 1,006,908 steps and 969,721, 37,187 fewer (3.7%), with the same
  console output. The first end-to-end run of the convention: it boots,
  and a scripted session (`ls`, `cat`, a pipe, `ls /etc`: fsd and ipd
  paths) prints the same lines, 4,700,669 steps and 4,558,130 (3.0%).
  The estimate in the investigation was about 15,000 (params 11,500 to
  12,500, returns about 3,500); the result is 2.4 times that. By a trace
  of the boot (kernel 493,698 steps to 460,906, 32,792 fewer; the rest
  of the boot, user mode, 513,177 to 508,784, 4,393 fewer):
  - the sites the estimate counted came out as modelled: `wake_lookups`
    24,200 to 16,181 (8,019, exactly 3 for each of 2,673 calls),
    `Desc::set` 5,205 to 1,041 (4,164, with `Desc::clear` 658 more),
    `ipc::notice` 884 to 260, `sched::enqueue` 11,834 to 11,001,
    `Proc::pid` 7,868 to 7,293, `take_page` 300, `alloc_page` 261,
    `free_page` 108;
  - `Proc::retry_if` is the miss in the other direction: 28,216 to
    36,566, 3 more steps for each of 2,782 calls (8,350). Its parameter
    is a Word, not Unsigned (callers pass -10 and -9), so its `trunc`
    to `i32` needs `li 4294967295` (two steps) and a `band`. The
    estimate charged one. The caller's gain and the callee's cost
    cancel: retry_if's callers and the callee together are about even
    (`Proc::rouse` 165 and `ipc::call` 756 are what is left);
  - the part the estimate did not model is the consumers: a value that
    now arrives or leaves as a word stays one in the code that uses it.
    Read off the assembly, `rk_release`'s loop over the process table
    compared a 64-bit value with a split (`band`, `bsh`, `band`), two
    `bxor`s, a `bor` and a mask reloaded from the frame on each turn
    (972 turns), and now it is one `lw` and one `beq`, the mask kept in
    a register. `rk_release` 38,895 to 27,376 (11,519), `rk_desc_ended`
    6,392 to 2,792 (3,600), `rk_pick` 26,938 to 23,612 (3,326),
    `rk_sys_receive` 48,413 to 46,570 (1,843): 20,288 steps, over half
    the gain. Only `rk_release` was read line by line; which word
    parameter or result feeds the other three was not traced.
- **One trylobite test follows the old convention.** On this build
  `uv run pytest` gives 2,366 passed and 2 failed, both
  `tests/test_trynum.py::test_word_chain_fuses_on_detrytus` (1 and 3
  harts; it passes with the e1dc2f2 binary). It expects one `bsh` in
  `chain_words`, the split of a word result into limbs. The function is
  local and its result is now a word returned in `a0`, so there is no
  split (`bsh` count 0); the joins of its limb parameters are as before.
  The expectation is the old convention's, to change in trylobite when
  it takes this detrytus (`rtrynum.rs` says the same in a comment).
- **Not done.** `retry_if`'s truncation could cost nothing: the callers
  pass -10 and -9, which LLVM's `range(i64 -10, -8)` on the parameter
  says (the translator skips `range`), and a state for "the low 32 bits
  are the word's own" would let `trunc` read the register. About 8,300
  steps in the boot, a change of its own. Per-site user-mode attribution
  (fsd, ipd, programs share addresses) was not done; the 4,393 is the
  difference of the totals.

### 2026-12-11 · An add whose result is only wrapped stays a word (#120)

An `i64` `add`, `sub` or `mul` is never a word source, so `lw`, plus or
minus a constant, then `sw` (a counter in the kernel's tables) made limbs
for the add, joined them, and only then stored: about 8 steps of add and
8 of join for one word instruction's worth of work. The investigation's
two options (a range per value, an add checked for overflow) both missed
that these need neither. The join already wraps the exact value to 27
trits, a word op wraps there too, and add, sub and mul commute with that
reduction, so when every use of the result wraps it to a word anyway (a
`sw`, `wadd` through `wsh`, another such op) the result is one word
instruction and the exact `i64` is not needed, provided the exact result
does not wrap at 2^64 (two words, or `nsw`). `wrap_only` in word.rs is a
backward greatest fixed point over those uses; a value it keeps is held
as a word but is not a word source, and reading one as an `i64` is an
internal error. Separately, `sdiv` and `srem` of two words are one `div`
or `rem` (the ISA truncates toward zero as LLVM does), where each was a
call to `ll$sdiv64` or `ll$srem64`. docs/rust.md "Arithmetic whose result
is only wrapped".

- **Nothing else moved.** The CLI corpus (71 asm outputs) is identical to
  9c77499. In trylobite's build (origin/main 064ff5d) `ipd-rust.s` is
  byte for byte the same, `fsd-rust.s` differs in one function of 182
  (`Server::out_trytes`, 1,086,982 to 1,085,820 bytes), `trykern.s` in 35
  of 259 (679,233 to 662,751 bytes, 19,879 to 19,222 lines): 25 hold a
  wrap-only op, 7 an `srem` of words (`rk_signal`, `rk_sys_hartinfo`,
  `rk_sys_info`, `rk_sys_proc`, `rk_sys_spawnas`, `sys_getcred`,
  `sys_setgroups`), the rest are register or spill choices.
- **Boot to the prompt**, `detrytus run --no-jit --stats --clock
  1767225600`, a fresh copy of the disk, two runs of each build with
  matched binaries (9c77499 and d2dae64, each with its own trylobite
  build): 879,123 steps and 852,673, 26,450 fewer (3.0%), the same in
  both runs, with the same console output but for the last line, "all
  processes exited after 26 timer interrupts" and now 25, which follows
  from the step count. `make benchmark` (`--seed 1958 --clock
  1767225600`): 176,773,070 and 173,524,943, 3,248,127 fewer (1.8%), the
  same `wc` output. A trace of each boot, attributed to a program and a
  function as in the #123 entry: kernel 524,518 steps to 505,806 (18,712
  fewer), fsd 273,383 to 265,785 (7,598), ipd unchanged. Of the benchmark,
  kernel 97,022,812 to 93,565,160 and fsd 27,251,246 to 27,247,618.
- **The sites, against the estimate** (steps of the whole function, boot
  then benchmark; the estimate was 13.4k kernel plus 3.8k fsd plus 1.9k
  for `srem` at boot, about 2.9M on the benchmark):

  | site | boot | estimate | benchmark | estimate |
  |---|---:|---:|---:|---:|
  | `Proc::ready` | 2,570 | 3.0k | 1,235,146 | 1.24M |
  | `mm::take_page` | 3,564 | 3.1k | 7,348 | |
  | `rk_sys_receive` | 1,194 | 0.8k | 694,388 | 0.55M |
  | `mm::free_page` | 504 | 0.6k | 2,128 | |
  | `Proc::flag_on` | 608 | 0.6k | | |
  | `ipc::flagged` | 522 | 0.5k | | |
  | `srem` of words (`ll$srem64`, `urem64`, `udiv64`, `mul64`) | 1,880 | 1.9k | 245k | 0.25M |
  | `Server::out_trytes` | 3,628 | about 3.8k (all of fsd) | 3,628 | |

  Also on the benchmark: `desc::io` 779,262 (estimate 0.64M),
  `harts::wake_one` 274,476, `rk_requeue` 92,613 (75k), `rk_device_irqs`
  60,432 (60k), `rk_sys_arm` 41,558 (57k). The kernel's wrap-only and
  `srem` sites at boot add up to 16.0k and `out_trytes` to 3.6k, 19.7k
  against the estimate's 19.1k, which is the result: the estimate held.
  - Where it differs, the estimate counted the add, its join and its
    split as saved and not the one `addi` that replaces them (once per
    execution: 166 for `Proc::ready`, 36 for `free_page`), which explains
    166 of `Proc::ready`'s 418 short. `take_page`, `rk_sys_receive` and
    the benchmark's `desc::io` and `wake_one` gained more than modelled
    because a result that stays a word also removes the masks and spills
    of its consumers in the same function; only the first was not traced
    line by line.
  - 26,450 is more than the 19.7k those sites explain. The rest is
    code that did not change running a different number of times, because
    the timer interrupts land elsewhere in a shorter run: functions whose
    translation is identical in both builds, kernel about 1.7k (`rk_pick`,
    `rk_syscall`, `mem::user_at`) and fsd 3.7k (`Server::read`,
    `Windows::find`, `fsd_main`), and on the benchmark `piped` 6,339,273
    to 6,552,431, 213,158 more. This is inferred from the code being
    identical, not traced further.
- **Division by zero is not the same on every path.** A word `div` gives
  quotient 0, as does a narrow type, and `ll$sdiv64` gives -1 (1 for a
  negative dividend), so an `sdiv` of words by a zero divisor now gives 0
  where it gave -1. Rust checks for zero first, so only undefined
  behaviour reaches it. #134 (trap on division by zero) would end the
  difference.
- **One trylobite test follows the old convention.** `uv run pytest -n 6`
  on this build: 2,366 passed, 1 skipped, 2 xfailed and 2 failed, both
  `tests/test_trynum.py::test_word_chain_fuses_on_detrytus` (1 and 3
  harts), the failures the #123 entry names.
- **Not done.** A range per value (a width plus a non-negative bit) would
  add about 0.5k at boot beyond this, mainly `rk_sys_brk`'s `sext` plus a
  constant used by further arithmetic, and is the way to prove an add that
  has an operand on limbs. `udiv` and `urem` of words need both operands
  known not to be negative, which that bit would give; they and the
  `sdiv`s that divide `i64` loads (`mm::spawn`, `spawn_file`, fsd's
  `Server::spawn`) still call the helpers. #133 (a parameter used only as
  an `i32`) is related: it is the same question of which bits a use
  demands, mod 3^27 here and mod 2^32 there, and `retry_if`'s `trunc`
  would be its first case.

### 2026-12-11 · A parameter that is only truncated is its low limb (#133)

#123 made `Proc::retry_if`'s parameter a Word but not Unsigned (its
callers pass -10 and -9), so the `trunc` to `i32` that is its only use
cost a mask on every call, and gave back what the callers had gained. A
callee whose every use of an `i64` parameter is a `trunc` to `i32` or
narrower cannot tell the value from its low 32 bits zero-extended, so it
may take those as an Unsigned parameter, and only the caller changes: it
passes the low limb. That is the state Low32, given after #123's pass
settles (nothing flows out of such a parameter, so the table stays a
fixed point). It says nothing of the callers' values, so it also serves
parameters that were limbs, whose high limb is no longer passed.
docs/rust.md "Words across calls to local functions".

- **Figures**, measured as in the #120 entry (trylobite 064ff5d, matched
  builds of 50435db and 7b4e7f1, two runs each): boot 852,673 steps to
  845,493, 7,180 fewer (0.84%), with the same console output; `make
  benchmark` 173,524,943 to 173,397,544, 127,399 fewer (0.07%). The
  estimate was 5.6k and 95k, for `retry_if` alone.
- **What changed.** `ipd-rust.s` has no such parameter and is byte for
  byte the same. `retry_if` is 15 instructions to 13; `rk_ipc_ended` is
  140 to 120, `desc::hand` 229 to 217, fsd's `Server::stat` 222 to 177.
- **The caller's mask.** For a word that may be negative the mask moves
  to the caller, and is made where the value is defined, so a path that
  does not make the call pays for it too (a loop that rarely calls is
  the bad case). Here it costs next to nothing: no function grew by more
  than three instructions (`desc::named`, which forwards two words to
  `desc::count`). Placing it at the call is the fix if it ever shows.
- **Not done.** A parameter only passed on to another Low32 parameter
  (`desc::named`), and uses other than a `trunc` that read only the low
  limb.
- **trylobite's tests** on b43bdae: 2,366 passed and 2 failed, the ones
  the #123 entry names.

### 2026-12-11 · Register names do not depend on a function's place (#131)

The allocator works through virtual registers in the order of their
names, as strings, and the names `%1`, `%2`, ... run on through a
module, so a function whose numbers crossed a power of ten was allocated
differently from the same function elsewhere, and a change in one
function renamed registers in later ones. `alloc::vreg` now names them
`%` and eight digits counting down from 99,999,999: one width, so the
order is the numbers', whatever they start from. Nothing else in the
allocator changes. A function still depends on the rest of the module
where it is meant to (the word ABI of #123, inlining, shared helpers,
label numbers).

- **The order was chosen by measuring.** #131 expected the same
  instructions with other register names. That cannot hold: the order
  decides which value is simplified first, so also which is spilled and
  which gets a saved register. trylobite 064ff5d, matched builds,
  `--clock 1767225600`, figures as in the #120 entry; instructions are
  the Rust of the kernel, fsd and ipd:

  | order of names | boot | benchmark | instructions |
  |---|---:|---:|---:|
  | before (plain numbers over the module, as strings) | 845,493 | 173,397,544 | 52,364 |
  | **reverse of creation (chosen)** | 833,880 | 173,010,012 | 52,189 |
  | creation | 844,899 | 173,140,628 | 52,275 |
  | first appearance | 847,342 | 172,853,080 | 51,706 |
  | reverse of first appearance | 842,282 | 173,347,545 | 52,906 |
  | plain numbers from 0 in a function, as strings, by creation | 841,178 | 173,029,597 | 52,360 |
  | the same, by first appearance | 842,067 | 173,134,342 | 51,930 |

  So the boot is 11,613 steps fewer (1.37%) and the benchmark 387,532
  (0.22%). No test pins the order itself, only that it does not depend
  on where the numbers start. First appearance is smallest and best on
  the benchmark, worst at boot: a better heuristic than any fixed order
  may be there to find.
- **Translation time** is the same.
- **trylobite's tests** on this output: 2,366 passed and 2 failed, the
  ones the #123 entry names.

### 2026-12-11 · Translating big functions is near-linear, and about 2.5 times faster (#129)

All of #129's time was the register allocator (`alloc::finish`, 93% of
translating trylobite's fsd), and the output is byte for byte what it
was. Four causes, found by profiling:

- **A chain of copies** (a run of `freeze`s) was walked again for each
  copy in it when `reuse` read through them. Each is now pointed
  straight at the start. This is the issue's first case.
- **A chain of dead instructions** (the unread high halves of a run of
  `i64` operations) went one link a round, each round solving liveness
  afresh. A round now goes back through each block without counting what
  a removed instruction reads.
- **`reuse`'s held values** were a list, scanned as strings at every
  line. They are now in a map, with the registers each reads beside it.
- **Registers were strings** and liveness a set of them for every line.
  A pass now numbers them, in the string order the picks depend on, and
  walks each block with one live set.

| user seconds, release | before | after |
|---|---:|---:|
| 8,000 freezes in a row | 4.31 | 0.04 |
| 120 selects whose results all stay in use | 2.51 | 0.05 |
| 2,000 wide diamonds | 0.79 | 0.40 |
| fsd | 1.16 | 0.48 |
| ipd | 0.56 | 0.23 |

- **Identity.** In trylobite 064ff5d the Rust of the kernel, fsd and ipd
  and all 64 programs on the disk are identical; so are some 245,000
  generated functions, a tenth of which spill.
- **Guards.** The timing guard in tests/ll.rs now has three shapes:
  diamonds, freezes and dead halves.
- **Still quadratic:** a chain of dead instructions spread over many
  blocks loses one link a block each round (2,000 blocks, 8.7 s), and
  `spill` rewrites the whole function for each value it spills. Neither
  is in real code so far. Finding dead values in one pass (an
  instruction reads only if what it writes is read) would fix the first
  and also remove dead values carried round loops, which changes the
  output.

### 2026-12-11 · What to spill weighs what it costs (#125)

When no register was left, the allocator spilled the value with the most
neighbours, however often it was used. fsck's sign-bit constant,
written once and read 506 times, was reloaded from the frame at each
read. It now spills the value with the most neighbours per load and
store spilling would add (`Graph::spill_worth`), counted by lines, not
by how often they run. A spill's own temporary is worth nothing, so
simplify now takes it out last and colours it before its neighbours;
before, a busy one could come out early. Only this whole rule was
measured, not that part of it alone.

| trylobite 064ff5d | before | after |
|---|---:|---:|
| boot steps (`--clock`) | 833,880 | 821,972 |
| instructions: kernel, fsd, ipd | 52,189 | 48,284 |
| fsd's loads from the frame | 5,035 | 1,835 |
| `rsort < words > s1`, only fsd changed | 386,138,594 | 380,514,462 |

- **The benchmark** went from 173,010,012 to 173,431,980 steps (+0.24%).
  That rise is not this change's code. With only sshd changed, which at
  boot only waits in `accept`, `rsort < words > s1` takes 9.0M more steps:
  sshd's boot reads put rsort's blocks in other fsd windows, and
  `Windows::find` scans the windows in order, so each hit costs more
  (trylobite#261). Until that is fixed, the benchmark moves by a few
  tenths of a percent with any program's code, and can't judge a change
  of that size.
- **Also tried:** weighing a use by 4 or 8 per loop level (boot 822,301
  and 822,925, a little worse); dropping a reload when the register
  still holds that slot (boot 826,866 alone, 821,132 with this change);
  making a small constant again instead of reloading it, as the issue
  proposed (no change on top of this one). None of them is here.

### 2026-12-12 · Ternary floats reach Rust as builtins (#118)

Rust had no way to the core's own floats (isa.md 7.11). Each 7.11
instruction is now a `detrytus.*` builtin, one instruction each, on
floats held as words: `fadd`, `fsub`, `fmul`, `fdiv`, `fsqrt`, `fma`,
`fmin`, `fmax`, `fcvt.f.i`, `fcvt.i.f` give a word; `fcmp`, `feq`,
`flt`, `fle`, `fclass` an `i32` limb, with the `band` `wcmp` has.

- Rounding is to nearest only, with one exception, `fcvt.i.f.rtz`:
  Rust's `as` truncates, and nearest gives 3 for 2.7. A mode argument
  on every builtin would cost each call for modes nothing uses yet.
- The allocator keeps every float instruction even when its result is
  unused, since most raise flags in `fcsr` (all but `fmin`, `fmax`,
  `fcmp` and `fclass`); it neither reuses one result for another nor
  drops it. A test reads the divide-by-zero flag of an unused `fdiv`.
- The names follow the mnemonics (`fcvt.f.i`, as `fence.vm`), not the
  issue's `fcvt_f_i`.
- tests/ll/tfloats.rs checks results against words worked out from
  7.11's text alone, and `fma` against `fmul` then `fadd`. A test in
  ll.rs checks the rounding exception: a sum 4/9 of a place below
  exponent 0's bottom significand rounds to exponent −1's largest.

`trynum::Float` in trylobite is the next step, once this is pinned.

### 2026-12-12 · Integer division by zero traps (#134)

`div`, `rem`, `divr` and `remr` by zero gave quotient 0 and remainder
`rs1`, the RISC-V choice, which leaves the check to software: a missing
one yielded a plausible number. They now trap with a new exception
cause, +10 (ISA 0.16).

- **`tval` is the instruction word**, as for an illegal instruction.
  `tpc` already gives the address, so `tval` carrying it again would
  add nothing, and the dividend is in a register the handler can read
  (`rd` is untouched, so every operand is still there). No
  compressed form divides, so a bundle slot never traps this way.
- **`rd` is not written**, as with every other trap.
- **`edeleg` delegates it like any cause**, so a kernel takes its
  programs' divisions by zero (trylobite will map them to `SIGFPE`).
- **The core decides; the JIT defers.** `alu::div_trunc` and
  `div_round` return `None` for a zero divisor and the hart raises the
  trap. Compiled `div` and `rem` leave the instruction to the
  interpreter when the divisor is zero, one compare and branch before
  the host division; `divr` and `remr` already ran on the core.
- **Every translator path traps.** Word division, narrow types and the
  `wdiv`/`wrem` builtins are the instruction. The limb helpers sent a
  zero divisor to the bit loop (so `sdiv i64` by zero gave -1, or 1 for
  a negative dividend, ending #120's noted difference): `ll$udiv64` now
  checks for zero off its fast path, which already excluded it, and
  calls `detrytus.wdiv`; `ll$udiv128` checks before its loop. `urem`,
  `sdiv` and `srem` reach these through `udiv`. Inline wide division is
  by constants from 1 to 2^25 only.
- **Rust programs are unaffected**: rustc checks for a zero divisor
  before it divides, so translated Rust never reaches the instruction
  with zero. The trap is the backstop for assembly, Trice and languages
  without that check.
- **An unused quotient still traps.** The allocator keeps every `div`,
  `rem`, `divr` and `remr` even when nothing reads its result, as it
  keeps loads, so Trice's `x / 0` traps whether or not its value is
  used. Measured on trylobite (origin/main at the time): the allocator
  had dropped 35 divisions in the whole build, all by nonzero constants
  (`rem` by 10 and the like); keeping them changes neither boot
  (821,723 steps) nor the benchmark (173,309,186).
- Programs that divided by zero and relied on the old result changed:
  conformance/devices/block.toml ran into its page list and executed
  `.word 5`, a `div zero, zero, zero`, so it now jumps over it.

### 2026-12-12 · A 64-bit multiply of a 32-bit value is done in line (#142)

A 64-bit `mul` of two variables called `ll$mul64` whenever a module had
more than one: a full 64×64 product in 16-bit pieces, ten piece
products and a call, about 44 steps. Profiling for #107 found it was
46% of an ssh session, from curve25519's u32 field backend, which only
multiplies zero-extended `u32`s. When an operand is known to fit 32
bits (its high limb is zero, or the word analysis holds it as 0 to
2^32 − 1), the multiply is now done in line, where `wide_mul` already
drops zero pieces: four products for two such operands, seven for one.

Matched builds, trylobite origin/main (`--no-jit --clock 1767225600`;
the ssh session is ssh-keygen then `ssh 10.0.0.2 wc < sbig`, 100 KB,
`--net loop --seed 1958 --ram-pages 6561`):

| | before (98d3745) | after |
|---|---|---|
| ssh session | 286,244,911 | 197,220,983 (−31.1%) |
| boot | 821,723 | 821,867 (+144) |
| benchmark | 173,309,186 | 173,308,912 |
| ssh / sshd / ssh-keygen size | 130,962 / 143,814 / 62,520 | 142,746 / 155,614 / 68,920 |

The programs grow 8 to 10%: each multiply is about twenty
instructions in place of a call. Boot and benchmark move by a few
hundred steps, within what code layout alone moves them (trylobite
#261).

### 2026-12-12 · `detrytus ll --no-binary-float`

trylobite stopped mapping the binary floating point coprocessor (page
−15) once its programs had the machine's ternary floats (trylobite
#263). Its Rust subset forbids `f32` and `f64`, but a review found one
reach a program anyway through core (`Duration::as_secs_f64`), and with
the page unmapped that is a page fault at run time. A source-level
rule cannot see what core pulls in; the translator can.

- **What is refused:** any `Op::Fpu` in a function `detrytus ll`
  translates, which is the only way its output reaches page −15
  (`FPU_CENTRE` is used nowhere else). An operation the parser expands
  into a call to a `lower/float.ll` function that uses the device is
  named at the caller, so the error points at the program's code, not
  the library. The error is the function, as the IR names it (nothing
  in the translator demangles), and the IR line.
- **Translated functions only.** The check runs on what the roots
  reach, after `reachable`, not on every function in the module: core's
  float functions sit in every module a program links, and failing on
  code that is never emitted would make the option unusable, while that
  code can never run. A test pins it: a module with `fadd` in a
  function `main` does not reach passes, and fails with that function
  as the root.
- **The device, not the type.** Float operations done on the bits
  (`fneg`, `fabs`, `copysign`, `bitcast`, and `frem` on doubles, whose
  `fmod` is integer long division) pass: they cannot fault. Refusing
  every `double` would be a stricter rule with no machine reason.
- **A library function reached otherwise** (its address taken, an
  alias, a `--root`) is refused at itself, in `lower/float.ll`, with its
  IR line. Review found that path panicked: `with_float` copied
  float.ll's functions into the module but not their IR text. It now
  copies the text with each function, alias, global, type and
  declaration it adds, so every diagnostic can quote them, rather than
  this one falling back to no text.
- **Not with `--prune`,** which writes IR, not code: the check belongs
  to translating that IR, so the pair is a usage error rather than an
  option accepted and ignored.

### 2026-12-12 · Division the translator makes up never traps (#151)

#134 made a division by zero trap, which is right for a division the
program asked for: LLVM makes it undefined behaviour, and rustc checks
the divisor first. It is wrong for a division the translator made up to
build something else, where a divisor of 0 can come from IR that is
legal. A variable `shl` above 20 bits was one: it dropped the bits that
would pass the type with `rem x, 1 << (bits - n)`, whose divisor is 0
once n passes the width. LLVM makes that shift poison, not undefined,
so rustc runs it and selects the result away (trynum's `B32::shl` is
`shl i32 %b, %n` then `select (n < 32), %shl, 0`), and `B32::shl(33)`
trapped with cause +10.

- **The fix masks instead of dividing**: `band x, (2^bits - 1) >> n`,
  the same bits within the width and 0 from it on: 5 instructions where
  the remainder took 6 up to 24 bits, and 6 as before above, where the
  mask no longer fits `addi` and takes a `lui`. Clamping the
  shifted-down amount at 0 (a `max` before the `rem`), which the issue
  suggested, also works, but adds an instruction and keeps a division
  in a shift.
- **The rule:** a `div` or `rem` the translator emits for its own
  purposes has a divisor that is nonzero for every input the IR allows,
  poison included. Only the program's `udiv`, `sdiv`, `urem`, `srem`,
  Trice's `/` and `%` and the `wdiv`, `wrem`, `divr` and `remr`
  builtins may trap.

The audit, at the commit that fixed the shift (lines as there):

| site | what it divides | divisor | zero? |
|---|---|---|---|
| ll/lower.rs:141, `ll$st2` | a 2-byte store split into bytes | 256 | never |
| ll/lower.rs:1139, variable `shl` above 20 bits | the bits that fit, `x mod 2^(bits - n)` | was `1 << (bits - n)` | **was**, for n > bits: now a `band`, no division |
| ll/lower.rs:1213, 1215, `mul` in 16-bit halves | each operand's high half | 65,536 | never |
| ll/lower.rs:1469, `llvm.umul.with.overflow` | `(2^bits - 1) / max(a, 1)` | `max(a, 1)` | never, whatever `a` holds |
| ll/lower.rs:1837, `reverse_pieces` (`bswap`, `bitreverse`) | a piece down to place 0 | `2^from`, from at least 1 | never |
| ll/lower/wide.rs:200, 201, `wide_divmod` | a wide `udiv` or `urem` by a constant, a digit at a time | that constant | never: only 1 to 2^25 − 1 reach it (`wide_bin`, `wide_helper`) |
| ll/lower/wide.ll:26, `ll$udiv64` | the fast path's `wdiv` | the program's divisor | only when the program's is 0, the trap #134 wants: the fast path needs 1 or more, and the long path sends only 0 there |
| ll/lower/wide.ll:202, `ll$udiv128` | `wdiv(1, d)` | the program's divisor | only when it is 0, on purpose |
| ll/lower/wide.ll, `ll$urem64`, `ll$sdiv64`, `ll$srem64` and the 128-bit ones | through `ll$udiv64` or `ll$udiv128` | the program's divisor or its absolute value | only when the program's is 0 |
| codegen.rs:1850 (Trice) | a pointer difference by the element size | the size: 0 is refused, 1 and 3 take no division | never |

The program's own, which keep trapping: ll/lower.rs:1115 to 1120
(narrow `udiv`, `urem`, `sdiv`, `srem`), 1721 and 1722 (`wdiv`,
`wrem`), 2172 (an `sdiv` or `srem` of words), the 64- and 128-bit ones
routed to the helpers above (wide.rs:230 to 241), and Trice's `/` and
`%` (codegen.rs:1765, 1766, 1869, 1870) and `divr` and `remr`
builtins. ll/lower.rs:2680's `/` is in an assembler expression for data,
by a power of 256, worked out when the program is assembled. Nothing
else under rust/tc divides: the allocator adds no instruction of its
own, ir.rs's expansions (funnel shifts, min and max, saturating
conversions) make no division, and lower/float.ll divides no integers.

- **The shifts the translator makes** reach the fixed arm too, and
  never passed the width: ir.rs's funnel shifts shift by less, and
  wide.ll's `ll$shl64`, `ll$lshr64` and `ll$ashr64` shift an `i32`
  left by at most 32 (`32 - n` when n is 0), where the old divisor was
  1. So they never trapped, and now could not.
- **Seen in passing, not changed:** ir.rs takes a funnel shift's count
  with `and w − 1`, which is the count mod w only when w is a power of
  two. An `fshl` on an `i24` would be wrong. rustc's rotates are on
  8 to 128 bits, all powers of two (reasoned, not tested).
- **Measured on trylobite** 0bc6964, matched builds of 06ccb37 and this
  change (each built then run before the other, `make clean
  clean-rust` between): `make benchmark` 163,425,123 steps both, the
  same `wc` output; boot to the prompt (`--no-jit --stats --clock
  1767225600 --seed 1958`, input at end) 804,191 steps both, the same
  console output. The kernel and fsd are byte for byte the same; ipd,
  sh, ssh, ssh-keygen and sshd changed, so their variable shifts are
  not on either path (inferred from the equal counts, not traced).

### 2026-12-13 · A funnel shift's count is taken mod the width, not masked (#153)

`llvm.fshl` and `llvm.fshr` shift by the count mod the width. ir.rs took
it with `and c, w - 1` (and `inv` as `c xor (w - 1)`), which is that
only when w is a power of two. #151's review found it: `fshl.i24(1, 0,
8)` gave 1, not 256, because `8 & 23` is 0. The constant path had the
same fault, and a constant count held signed (all ones is -1) took a
further wrong turn once it was reduced.

- **A power of two keeps the mask**, which is the cheapest form, so
  every width rustc emits (8 to 128) produces the same code as before.
- **Any other width divides**: a constant count is folded, a variable
  one is `urem c, w` then `inv = sub (w - 1), c`. The divisor is the
  width, a nonzero constant, which meets #151's rule that a division
  the translator makes up never traps. On a wide width that is not a power
  of two (i33 to i255, WIDE_BITS, except i64 and i128) the `urem` goes
  through `wide_divmod`, whose divisor stays at most 255, so the rule
  holds there too; the variable `shl` that follows is refused past 32
  bits ("shl of N-bit integers by a variable amount is not supported
  yet"), as it was before, so a variable count on a wide odd width is
  a clear refusal, not wrong code
  (MEASURED on i48, i129, i200 and i255, the same at da5c615).
- **The constant fold is `(c mod 2^w) mod w` for every width**, without
  forming 2^w once that does not fit. The parser reads an integer
  literal into an `i128` (`text.parse()`; a literal beyond it is a
  "bad number" refusal), so the count is held signed, and all ones is
  -1 at every width (TRACED). Up to i126 it is `rem_euclid(1 << w) %
  w`. From i127 a non-negative `c` is below 2^127, so already below
  2^w, and `c % w` is exact; a negative one is `2^w + c` (its
  magnitude is at most 2^127), so the count is `(2^w mod w + c mod w)
  mod w`, with `2^w mod w` by squaring (`pow2_mod`). The first version
  shifted `1 << w` for every odd width and overflowed from i129: a
  panic in debug, a wrong count in release (found in review, MEASURED).
- **Refusing the width** with a translation error was the alternative.
  It is quicker, but it moves the problem to whoever first meets a
  funnel shift on an `i24`, and the correct expansion is three
  instructions.

The audit of other places that reduce a count with a mask, over rust/tc
(a grep for `& (w - 1)`, `wm`, `& 31`, `& 63`, `& 127` and the rotate
and funnel names, TRACED): ir.rs's funnel shift was the only one.
`wide.rs:30` masks a constant to a width it was given, not a count, and
the shifts in lower.rs and wide.ll take a count the program must keep
below the width (poison otherwise), so none reduces it.

The tests: `rust/tc/tests/funnel_width.rs` runs `fshl` and `fshr` on
i24, i21, i31 and i12 (the odd widths; i12 is the narrow arm, 20 bits
and under) and i16 and i32 (controls), with a
variable and a literal count of 0, 1, w - 1, w, w + 1, 2w and all ones,
against `fshl_ref` and `fshr_ref` written from LangRef. The operands
come from globals, so nothing folds. MEASURED: the four odd-width tests
failed at da5c615 (the first miss at count 24) and the control passed;
all five pass with the fix. `funnel_past_128.rs` takes a constant
count on i129 (8, 134, all ones) and all ones on i127 and i255: it
panicked at the first version of the fold and passes now, and a
`pow2_mod` of 0 fails it. Four mutants fail it (`inv` as an xor on a
variable count, `and` for `urem`, the constant not wrapped into the
width, `inv` as an xor on a constant count), as does breaking the
power-of-two mask.

Latent until now: in the real IR (core, alloc, compiler_builtins,
trystd, trynum and the trylobite programs) funnel shifts appear only on
i8 to i128 (#151's review, MEASURED), so no program changes.

MEASURED on trylobite 9a1d1df, matched builds of da5c615 and this
change (each built then run before the other, `make clean clean-rust`
between, its own program cache): `make benchmark` 162,696,091 steps
both, the same `wc` output; boot to the prompt (`--no-jit --stats
--clock 1767225600 --seed 1958`, input at end) 787,452 steps both, the
same console output. kernel/trykern.s, servers/fsd/fsd-rust.s and
servers/ipd/ipd-rust.s are byte for byte the same, as are all 64
programs of bin/ and sbin/ as built.

### 2026-12-13 · Parallel harts: the contract before the code (#114)

#114 plans an opt-in parallel mode, `run --threads`, one host thread
per running hart. Before any code depends on it, what it guarantees is
written down: platform.md "Rounds and parallel mode", and isa.md 0.17
(5.5, 7.9, 7.12). The decisions are the owner's, taken from Sherlock's
survey of the code at da5c615. Labels: **MEASURED** (the survey's
single-threaded microbenchmarks on an Apple A18 Pro, best of 7, two
runs; not the emulator), **TRACED** (read in code or docs),
**REASONED** (inference, to check before relying on it).

The rule throughout: rounds mode stays the reference, byte for byte,
and each thing it gives beyond the ISA is now named as rounds-only, so
software is written to the guarantee. Rounds mode gives sequential
consistency, new code seen on every hart at once, a reservation kept
across the hart's own stores, and waits that end within a round.

1. **Two RAM layouts behind one interface.** Rounds keeps one `i16` per
   tryte; parallel mode packs each word into one host `AtomicU64`
   (three tryte lanes and a spare one). One layout for both would cost
   rounds (MEASURED, packed against today's): word loads at parity,
   word stores +6 to 9%, tryte loads +23 to 26%, tryte stores +20 to
   24%, and the page-copy fast path `tmove` takes +34 to 98% per
   tryte, the path trylobite's httpd and fsd moved to with ISA 0.15.
   Rounds must not get slower. Rejected: one layout (those costs);
   `i16` per tryte with striped locks in parallel mode (MEASURED 4.9 to
   5.1 ns a locked word store against 3.6, uncontended; REASONED to
   scale badly contended); a word kept as its integer (REASONED: a
   division by 19,683 on every tryte access). Accepted: a second memory
   implementation, and later a second JIT code shape.
2. **`sc` is one compare-and-swap of the word and a reservation
   epoch.** `lr` puts an epoch in the spare lane, every store clears it
   in the same host access, and `sc` swaps only if the word still holds
   the trytes and epoch `lr` left. Plain stores pay nothing; another
   hart's store always fails the `sc` (MEASURED: the `sc` CAS 4.4 ns,
   uncontended). The price is that the hart's own store fails it too.
   Today it does not (TRACED: `break_reservations` keeps the current
   hart's, rust/core/src/bus.rs:451-459, held only by the unit test
   `a_store_breaks_other_harts_reservations_only`, no conformance
   case). isa.md 7.9 now says such an `sc` *may* fail, so rounds mode
   conforms unchanged; 7.9 also now says what rounds already does, that
   a trap ends the reservation (privileged.rs:88) and that a failed
   `cas` may act as a store of the value it read (hart.rs:1159-1162,
   the old value written back). trylobite's lock stores nothing between
   its `lr` and `sc` (TRACED: kernel/lock.s:25-31). **The contract
   requires** that an epoch is not reused anywhere on the machine until
   the epoch space wraps: counters kept per hart fold the hart's number
   into the epoch. The width stays open. **ABA** is closed in practice,
   not provably: an `sc` succeeds in error only if, inside one
   `lr`/`sc` window, the epoch space wrapped, the same epoch came back
   on the word, and the word came back to the trytes `lr` read. At high
   `lr` rates a 16-bit space wraps in milliseconds, so "in practice"
   rests on the epoch and the value recurring together, and nothing
   bounds the window (a long run of instructions, or a descheduled host
   thread). It is harmless wherever a value compare-and-swap would be
   correct (locks, counters, flags) and matters only to ABA-sensitive
   `lr`/`sc` algorithms; the one `lr`/`sc` user known today, trylobite's
   kernel lock, is not one (REASONED). The same case can let a `wrs` on
   the word sleep through the store, until the next store, an interrupt
   or its deadline (REASONED). isa.md stays absolute and the shortfall
   is named where conformance is claimed (platform.md Reservations,
   isa.md 5.5 and 7.9), not permitted by the ISA: a permission there
   would be forever, while a platform's shortfall can be closed later
   by wider epochs. Rejected: a value-only CAS, QEMU's way,
   under which a store and a store back go unnoticed, against 5.5's
   atomicity axiom, and `wrs` cannot see a same-value store; a side
   table with line locks, exact but needing a full fence on every
   plain store (MEASURED: 13 to 23 ns a store for the fence, against
   0.25 to 0.33 ns for the store alone).
3. **`time` is host microseconds in parallel mode.** One tick, one
   microsecond of the host's monotonic clock, shared by every hart: the
   rate `--clock` and live pacing already use (TRACED platform.md), and
   what trylobite assumes (TRACED: `QUANTUM` 10,000 ticks, "10 ms",
   trylobite include/layout.s:165). A live rounds run keeps that rate
   only over idle time, since pacing applies to idle skips alone. It is
   new: neither `--live` nor `Source::Told` moves `time` today, which
   is the round count everywhere (TRACED: machine.rs:432;
   `clock::Source` feeds only the power page's clocks). Rounds keeps
   the round count.
4. **`fence.i` is the contract for new code across harts.** isa.md
   7.12 now states it as a rule: `fence.i` orders every earlier memory
   operation of its hart before its later fetches, and a store by any
   hart or device is covered when it precedes one of those operations
   in global memory order. A hand-over by a flag set with `rl` or a
   lock released with `rl` therefore covers the writer's code once the
   running hart has seen it. The global invalidation of "Decoded code,
   kept until it is written" stays, as a best effort software must not
   rely on: a hart decoding a word while another stores over it can
   keep the old one until its own `fence.i` (REASONED). Rejected for
   now: `fence.i` alone, exact and cheapest, because trylobite never
   runs one (TRACED by the survey: only `fence.vm`, kernel/trap.s:88)
   and would run stale code on a recycled frame. trylobite#278 adds
   it; after that the best effort could go.
5. **Options.** `--threads` refuses `--max-steps` (it counts rounds)
   and `--trace` and `--mix` (both read one recorded stream of every
   instruction in order: TRACED rust/cli/src/main.rs:446-491).
   `--stats` reports wall time and each hart's `instret`. `debug` and
   the WebAssembly module stay rounds-only: a debugging session is
   worth most when it repeats a run ("Debugging several harts", above),
   and the module runs on a page's one thread. Rounds stays the
   default, and deterministic. `--device-latency realistic|none`
   (the owner's call, 2026-12-13) works in both modes: `realistic` is
   the default and each device's stated latency; `none` finishes a
   command in the next round (rounds) or when the host is done
   (parallel). One switch with one meaning in both modes, rather than a
   parallel-only one, so benchmarks and tests can drop device time in
   rounds mode too and stay deterministic (REASONED).
6. **Waiting parks the host thread.** Interrupts wake it explicitly
   (mailbox sends, device lines, interrupt controller writes that make
   one pending, hot-plug events; the timer by a timed sleep). A `wrs`
   also looks at its word again after a short timeout, since a plain
   store cannot wake anyone without a fence on every store (the side
   table's cost, above). So a wake-up can be late, and is not lost
   except in the ABA case of item 2. isa.md 7.9 said `wrs` returns "at
   the latest when" a condition holds, which even rounds mode meets
   only to a round; it now says a wake may come a little late, a delay
   the platform keeps short, but is never missed. Rejected: `wfi` and
   `wrs` as no-ops (the ISA allows it), which burns a host core per
   idle hart. (Amended 2026-12-18, #201: a `wrs` looks for 20 µs
   before it parks, since a guest lock's handoff then cost a host wake;
   `wfi` still parks at once. Log entry "A `wrs` looks before it
   parks".)
7. **The interpreter first, the JIT later.** The first `--threads`
   build interprets every instruction; compiled code for parallel mode
   is its own later stage. The interpreter already runs without the JIT
   (TRACED: `Machine::set_accelerator(None)`, `--no-jit`), and fences
   and AMOs need no JIT work, since the JIT leaves both to the
   interpreter (TRACED: accel.rs:72-93, `jit_system`). The interpreter
   runs at roughly a quarter of the JIT's speed (CONTEXT's sort
   benchmark), so that stage proves correctness and plumbing, not
   throughput; httpd under load is measured only with the JIT
   (REASONED).
8. **Atomicity.** Word accesses are single-copy atomic and always
   aligned (a misaligned one traps), so a word fits one host atomic.
   Tryte accesses are atomic, neighbours included (#115 depends on it:
   a tryte store into a packed word is an atomic update of that word).
   AMOs are atomic. Binary loads and stores and block operations are
   atomic per tryte only. 5.5 said a block operation was one access per
   tryte *or word* it visits; `wsum`'s words are now per tryte too, the
   one place ISA 0.17 narrows a guarantee, so one rule covers every
   block operation (REASONED: under the packed layout per-word reads
   for `wsum` would cost nothing, so this is for the single rule, not
   for speed). 7.14's "each unit's accesses are single-copy atomic"
   now says each tryte access is.
   - **A consequence: fences become host barriers.** Today `fence` is
     a no-op in the interpreter (TRACED: hart.rs:1177-1180) and the JIT
     never compiles it: `accel::class` puts it in `Class::Other`, so a
     compiled block stops before it (TRACED: accel.rs:72-81). That is
     right only because rounds mode is sequentially consistent. #114's
     text said the JIT lowers `fence` to nothing; that was `detrytus
     ll`'s lowering under the program lock ("Atomics through one
     lock"), since revised by #115. In parallel mode `fence` and
     `aq`/`rl` order as 5.5 says. 5.5's load-value axiom makes the model
     multi-copy atomic, which arm64 (since ARMv8) and x86-64 give and
     some hosts (POWER) do not (REASONED). Guest fences are rare, so a
     barrier's 13 to 23 ns (MEASURED) is affordable there and nowhere
     else.

**ISA 0.17.** The own-store `sc` rule and `wsum`'s narrowing change
what a program may rely on; the trap and `cas` rules, the `fence.i`
rule and the `wrs` wording state what was left unsaid. Rounds mode
conforms with no code change.

**Notes for stage 2** (the shared RAM):
- A `tmove` done as a memmove of host words must clear the epoch lane
  of every word it writes, since every store clears the stamp; so does
  a device's copy into RAM (a block read, a received frame).
- A write to the interrupt controller that makes an interrupt pending
  (ENABLE, ROUTE, COMPLETE) must unpark the hart it is routed to.
- A device thread copies a received frame into RAM before it publishes
  RX_STATUS, RX_LEN and the line under the device lock. Rounds sets the
  status first (net.rs:273-276, then bus.rs:358-365), harmless only
  because no hart steps inside `bus.advance()`; kept as is, that order
  would break isa.md 5.5's command ordering (TRACED).
- A hart thread that stores COMMAND or TX_COMMAND reads the scatter list
  or the frame inside the same device-lock critical section. Deferring
  that read until after the MMIO write returns would break isa.md 5.5's
  "right after the command store" (REASONED, review round 8).
- Drivers in trylobite have no plain `fence` (TRACED, round 1 of the
  review), so its block and network drivers lean on rounds mode's
  sequential consistency for the data they read after a command is done.

**Not decided:**
- Device locking: one lock for every device plus one device thread
  (the survey's proposal), or finer.
- Device latency figures for parallel mode. The owner decided
  (2026-12-13) that detrytus's devices keep realistic delays in parallel
  mode too, not "done when the host is". Open: the figures. Rounds
  mode's formulas read as microseconds give a block read 1.1 ms and a
  send 1 µs per octet, about 1 MB/s, the cap #103 called a
  self-inflicted slowdown; realistic figures for a disk and a link
  of the era the ISA imagines are still to be chosen. This narrows
  #103's direction for parallel mode: a device takes the time a real one
  would, while caps beyond that (#103's pacing) stay ruled out.
  (Decided 2026-12-18, #192 PR 4: fast hardware of today, a block
  command 20 + 10·COUNT µs and a send 5 + ⌈(TX_LEN + 24) / 125⌉ µs, a
  gigabit link; rounds mode's figures unchanged. See that entry.)

**Open questions:**
- The `wrs` re-check timeout, and whether platform.md states a bound
  (the survey suggests about 50 µs, capped). isa.md 7.9's "a delay the
  platform keeps short" points here.
- When the network link is looked at in parallel mode: rounds mode
  looks every `POLL_ROUNDS` (1,000) rounds.
- The epoch's width: 16 bits, or 19 with trytes packed at 15 bits.
- Whether `wsum` keeps per-word reads after all (item 8).
- Whether `--threads` needs `--live`, and what a fixed `--input` means
  without rounds.
- Hosts: CI runs x86-64 only (TRACED: .github/workflows/ci.yml), and
  #114's done-when asks for aarch64 too. Relaxed loads keep dependency
  order on both hosts' hardware but not in Rust's abstract model
  (REASONED).

No runtime test can fail on today's sequentially consistent rounds;
the litmus suite is #114's acceptance test, each case seen to fail
against a deliberately broken parallel build.

### 2026-12-13 · Multiplies: full ones counted alone, powers of 3 as `shi` (#147, #150)

Two small changes to how `detrytus ll` makes a multiply, found while
measuring #142.

**#147: only a full 64-bit multiply counts toward `ll$mul64`.** #142 did
a 64-bit multiply of an operand known to fit 32 bits in line, but the
count that decides whether a module gets the helper (two or more) still
included those, so a module with one full multiply and two narrow ones
called `ll$mul64` for the full one.

- **One predicate.** `full_mul64` (lower/wide.rs): no constant operand,
  and neither operand known to fit 32 bits (`high_zero`). `wide_bin`
  counts the multiplies it meets with it and uses it to choose the
  helper, so the count and the use are one decision.
- **Why the count moved into lowering.** Whether an operand fits is
  known only once the operand is lowered: a `zext`, but also a mask, a
  shift down or a word the analysis bounds leave a zero high limb. The
  old count read the IR and could not see those, so any predicate
  there would drift from the one `wide_bin` uses. The module is lowered
  with the helper on; if exactly one full multiply came up, that one
  function is lowered again with it off and its code replaces the
  first (translate_module). Modules with none or two or more are
  lowered once.
- **Module-level state.** `lower_function` keeps what a function adds to
  the module (the load and store helpers it calls, its `wide_calls`,
  its count of full multiplies) apart from the others, and
  `translate_module` joins them after the replacement. So the first
  lowering leaves nothing behind, `ll$mul64` included, and no helper is
  defined twice. Symbols, virtual registers and constants are only
  names and caches, which a second lowering of a function does not
  disturb. A test has the one full multiply (operands loaded from
  globals, so nothing bounds them; a constant argument would) in a
  function that also calls `ll$ld2` and `ll$udiv64`: the multiply is
  ten products in line, each helper is defined once and `ll$mul64` not
  at all. It fails with the swap disabled and with the first pass's
  `wide_calls` kept. `lower_function` asserts the module state is empty
  on entry, since anything added before it would be lost to the join.
- **Cost** (MEASURED, release CLI, median of 9 interleaved runs of
  `detrytus ll` on trylobite 9a1d1df's inputs): rsort 159.4 ms at
  9f3eb89, 228.5 ms with the whole module lowered again, 174.0 ms with
  the one function; kernel 227.7 / 228.3 / 233.9 and fsd 343.4 / 337.9
  / 337.3 (no module there has exactly one full multiply, so these move
  only by noise). The output is byte for byte the same as the
  whole-module shape's: the kernel, both servers and all 64 programs.
- **Rejected:** a second, IR-only predicate for the count (drifts, as
  above); lowering the whole module again (the first shape of this
  change: it costs a second lowering of every function in a module
  with one full multiply, rsort's included, for one function's code).

**#150: a multiply by a constant 3^k is `shi`.** `li` and `mul` became
`shi rd, rs, k`: isa.md 7.3 defines a left shift by k as `wrap(rs *
3^k)`, the low word `mul` gives, for any sign.

- **Where.** `pow3_exponent(c)` gives k for 3^k with k from 1 to 26 (k 0
  needs no instruction, and 3^27 no longer fits a word). `mul` uses it
  when either operand is such a constant and the multiply is one word
  instruction (`mul_in_word`, the condition the plain `mul` already
  had), and a `getelementptr` stride of 3^k uses it. The wrap to the
  type's width that follows stays. No `li` is made for the constant.
- **Left alone:** -3^k (`shi` then `neg` is still two instructions);
  64-bit multiplies (`wide_bin`, `wide_mul` by a constant is its own
  path); and a multiply `mul_in_word` sends to the 16-bit halves. That
  guard is conservative, the constant below 2^(41 - bits), and
  `shi_max_k` in the tests mirrors it: i32 by 3^6 = 729 and i24 by 3^11
  would fit a word (the largest i32 product, (2^32 - 1) * 729, is about
  3.13e12, under the word's 3,812,798,742,493) but keep `li` and
  `mul`. The exact bound would gain them, and would also let a plain
  `mul` take a constant of 512 to 887 on i32. Trylobite has no such
  multiply (MEASURED by Granny's review), so the gain is small and no
  issue was opened.
- **Tests** (ll.rs): a multiply by 3 either way round and a stride of 3
  are one `shi`, no `mul`, no `li`; strides 1 to 19683 get `shi` by
  their exponent or none; `x * 3^k` on i8, i16, i24 and i32 equals a
  plain multiply by the same constant loaded from a global and the
  host's product, for k up to what the width holds, 1, 0 and -3 beside
  them. Five mutants fail them (k off by one in `mul`, k off by one in
  the stride, the wrap dropped, 3^0 accepted, the word guard removed).
  The new tests failed at the parent. i20 is left out: an i20 loaded
  from a global keeps the bits above 20 its initializer wrote
  (MEASURED at 9f3eb89, unrelated to either change; detrytus#156).

MEASURED on trylobite 9a1d1df, release builds of detrytus at 9f3eb89,
at #147 and at both, each built then run before the next (`make clean
clean-rust` between, its own program cache):

| | 9f3eb89 | #147 | #147 and #150 |
|---|---|---|---|
| `make benchmark` steps | 162,696,091 | 162,695,601 | 162,241,403 (-0.28%) |
| boot (`--no-jit --stats --clock 1767225600 --seed 1958`, stdin /dev/null) | 787,452 | 787,452 | 783,875 (-0.45%) |
| `mul` / `shi` in trykern.s | 348 / 0 | 348 / 0 | 272 / 76 |
| in fsd-rust.s | 617 / 0 | 617 / 0 | 559 / 58 |
| in ipd-rust.s | 134 / 0 | 134 / 0 | 133 / 1 |
| in the 64 programs | 11,240 / 0 | 11,240 / 0 | 11,141 / 99 |

#147 changes one assembly file in trylobite, rsort's (the benchmark's
sort), by 490 steps; the kernel, both servers and the other 63 programs
are byte for byte the same. #150 changes the kernel, both servers and
45 programs. The benchmark gain is close to the 0.26% the issue
estimated as the most it could save (REASONED: the rest of the 0.30% is
a `mul` whose constant was not within four instructions of its `li`).

### 2026-12-13 · The hart reaches memory through a trait (#114, stage 1)

Stage 1 of parallel harts: a refactor with no change in behaviour, so
that stage 2 can add a second memory (packed words in host atomics,
"Parallel harts: the contract before the code", item 1) and stage 3 can
run each hart on its own host thread. Labels as above: **MEASURED**,
**TRACED**, **REASONED**.

1. **A `Memory` trait, compiled for each implementation.** `Hart`'s
   methods, `Mmu::translate` and its walk, the block operations and the
   `jit_*` helpers take `bus: &mut impl Memory` (rust/core/src/memory.rs);
   `Bus` implements it. Generic, not `dyn`, so rounds mode's code is
   instantiated for `Bus` alone and keeps its paths: no virtual call on
   a load or a store (REASONED; the wall times below are the check).
   `Hart` itself stays a plain struct, not `Hart<M>`, so `Machine`, the
   debugger, the CLI and the WebAssembly module name it as before. The
   trait holds what the hart uses and what stage 2 must be free to do
   its own way:
   - `read`, `write` with device dispatch, `check`, `is_ram`,
     `is_memory`;
   - `walk_read`, a read on no hart's behalf (no context, `&self`) for
     the page walk and debuggers, never of a device: in stage 2 it is
     where a page table entry's load chooses its ordering;
   - `update`, an AMO as one call: a read and a write on `Bus`, a
     compare-and-swap loop on a packed word;
   - `load_reserved` and `store_conditional`, one call each, since in
     the packed layout `lr` stamps the epoch and `sc` is one CAS;
     `holds_reservation` and `take_reservation`, all four given the
     hart's `Context` (item 3); breaking reservations on a store stays
     inside `write`, where stage 2's store clears the epoch lane in the
     same host access;
   - the block operations' fast paths as runs within one page
     (`copy_trytes`, `fill_trytes`, `read_trytes`), so the raw-pointer
     code for the `i16` layout moved from block_ops.rs into the bus,
     and stage 2 can do a run as host words with the epoch lane
     cleared (that note's first bullet). They are safe methods, so the
     bus checks a run's bounds itself (`in_page`) and refuses one that
     is empty or leaves its page, which sends the caller a unit at a
     time. The first version trusted the caller's bounds, so safe code
     could write past a page's allocation (found in review;
     rust/core/tests/memory_runs.rs failed then, MEASURED);
   - `mark_code` and `code_writes`, for decoded code.

   The trait's docs give the contract every implementation keeps
   (isa.md, platform.md) and mark what only rounds mode adds, such as a
   hart's own store keeping its reservation. The first version stated
   the bus's behaviour as the contract (found in review).
2. **`sc` does what it did, in a new order.** Before, the bus used the
   reservation up first, and the store was translated only if it had
   held, so a failing `sc` never faults. Now the `Sc` arm of
   `reserved_or_system` asks `holds_reservation` without using it up;
   if it holds, `Hart::store_conditional` translates (a fault there
   uses the reservation up, as before) and `Memory::store_conditional`
   uses it up and stores, as one call, which is where stage 2's CAS
   goes; if not, the arm uses it up. Asking and using up are split
   around the translation, which is the same only because translation
   never touches a reservation: a walk only reads (`walk_read`), and
   the TLB is the hart's own (TRACED: mmu.rs). No test held the "never
   faults" half: a version that translated first passed everything
   (MEASURED), so rust/cli/tests/reservations.rs now does, in its own
   commit before the trait. It passes at 34dc01d and fails on that
   mutation (MEASURED).
3. **The per-access state moved out of `Bus` into a `Context` the hart
   owns.** `Bus` kept `current` (whose access this is), `touched_device`
   and `broken` (the count of reservations a store broke) for the hart
   running at the time; the machine set `current` before each hart's
   turn. With one hart per thread there is no "current" hart on a
   shared bus. Now each `Hart` has a `Context` (its number, whether it
   reached a device, how many reservations it broke) and passes
   `&mut self.context` to every access. Owned by the hart, not passed
   down from the machine: the hot path gains no indirection, the JIT's
   plumbing is unchanged (`jit_*` already take `&mut self`), and in
   stage 3 the thread that owns a hart owns its context with it, so
   nothing per access is shared (REASONED). `fast_rounds` reads
   `touched_device` and `broken` from the hart's context instead of the
   bus. The reservation calls take the context too, not a hart number,
   and the machine hands them the hart's own (`can_wake`, a stopping
   hart).

   **What lives in `Context`, and what in the `Memory` value.** Every
   method takes `&mut self` on the memory as well, which implies a
   value per thread in parallel mode. The rule: state that belongs to
   the hart, whichever thread runs it, and that the machine may look at
   between steps, lives in `Context`; the `Memory` value is the means
   of access and holds no hart's state. In rounds mode that value is
   the one bus. In parallel mode it is a handle per hart thread onto
   the shared RAM and the devices' lock. So the reservation as the hart
   saw it (the epoch and the trytes `lr` read, which `sc`'s
   compare-and-swap needs) goes in `Context` in stage 2, beside the
   hart's number, as does a per-hart epoch counter if the epochs are
   counted per hart (contract item 2). Rounds mode keeps reservations
   in the bus's table, where another hart's store finds them, and
   needs nothing more in the context (REASONED).
4. **`now` stays on `Bus`.** The stage's plan listed it with the
   per-access state, but it is the devices' clock, not an access's:
   every hart of a round sees the same value, and only the machine
   writes it, outside unit tests (TRACED: machine.rs:293, 307 and 433,
   from `self.time`). In parallel mode it is the host's microseconds,
   shared by every hart (contract item 3). A copy per hart would be
   one more thing to keep equal.
5. **`Disk` and `Link` are `Send`**, so a device thread can own them;
   a test (`the_devices_can_move_to_another_thread`) states it for
   every device and for `Bus`, and failed to compile without the
   bounds (MEASURED). Every implementation, the CLI's `FileDisk`,
   `UdpLink` and `UserLink` included, already was (MEASURED: the
   workspace builds).
6. **Left out, for stage 2 or later:**
   - `ram_page`, `jit_page`, `jit_view`, `reserved_by_others` and
     `code_pages` stay on `Bus`: they hand compiled code pointers into
     the `i16` layout, and the JIT for parallel mode is a later stage of
     its own (contract item 7);
   - the `Accelerator` trait and `Machine` stay on `Bus`;
   - `reserve`, `peek`, `poke` and the devices' `advance` stay inherent:
     tests, loaders and the machine's own loop, not a hart's accesses;
   - no shared RAM, no threads, no `--threads`.

**Closed by ISA 0.18 (see the entry "ISA 0.18" below): `sc` may fail
when it reaches another physical word.** Was: must `sc`'s word be
`lr`'s physical word? The hart
compares only the virtual addresses of its `lr` and `sc`, and the bus
stores wherever the `sc` translated to. So after `lr` of x, a change of
page table that moves x to another physical word (a `ptbr` write, or
another hart's PTE store, with no trap between), and `sc` of x, rounds
mode stores to the new word if nothing broke the reservation on the
old one (TRACED: hart.rs `Sc`, bus.rs `store_conditional`, which takes
the reservation by hart and does not compare addresses). A
compare-and-swap of the reserved word, as parallel mode plans, fails
that `sc`: the new word never had the epoch. isa.md 7.9 fails an `sc`
when the hart holds no reservation "on its word". Read as the physical
word, rounds mode does not conform here; read as the virtual address,
parallel mode's failing `sc` does not, since 7.9 stores whenever the
reservation holds. So the question is which reading 7.9 means. Saying that an
`sc` fails, or may fail, when it reaches a physical word other than the
one its `lr` reserved would make both conform; rounds mode could then
keep its behaviour as a "may". The behaviour predates stage 1. The
Memory trait's docs name the case.

A comment was wrong on the way: the interpreter's no-op fences said
the decode cache is keyed by word value. It is kept by physical page
and offset and dropped by every hart once a store hits a decoded word;
the comment now says so, and that parallel mode needs host barriers
there.

MEASURED on trylobite 9a1d1df, matched release builds of 34dc01d and
this change, before review (fe306ee) and after it (0a7086c), each
against 34dc01d (each built then run before the other, `make clean
clean-rust` between, its own program cache): `make benchmark`
162,696,091 steps, the same `wc` output; boot to the prompt (`--no-jit
--stats --clock 1767225600 --seed 1958`, stdin /dev/null) 787,452
steps, the same console output. kernel/trykern.s,
servers/fsd/fsd-rust.s, servers/ipd/ipd-rust.s and all 64 programs of
bin/ and sbin/ as built are byte for byte the same; the disk images
differ only where the disk tool stamps the host's time (TRACED:
tools/rust/tryfs `now()`). Every detrytus example (examples/, with the
options conformance/examples/examples.toml gives, `harts` with 3 harts
and with 1, `net` on `--net loop`), JIT on and off, prints the same
output, step count and exit status on both builds.

MEASURED wall time on an Apple A18 Pro, runs interleaved, only the
detrytus process timed, each on a fresh copy of its disk. "Per pair" is
the median of each pair's (or round's) ratio to 34dc01d, which the
machine's drift between sets does not move; the first pair of a set,
run before the machine is warm, is left out where marked.

| workload | build | runs | 34dc01d median | this change | per pair |
|---|---|---|---|---|---|
| `make benchmark`'s run, JIT | fe306ee | 15 | 4.149 s | 4.154 s | +0.54% |
| the same, order alternating | fe306ee | 20 | 4.117 s | 4.121 s | +0.28% |
| the same | 61045df | 15 | 4.273 s | 4.317 s | +0.48% |
| the same, three-way, order rotating | 61045df | 21 | 4.105 s | 4.101 s | +0.33% (first left out) |
| | 0a7086c | | | 4.108 s | -0.04% (first left out) |
| `--no-jit` | fe306ee | 10 | 6.757 s | 6.705 s | -0.97% |
| the same | 61045df | 12 | 6.918 s | 6.830 s | -1.70% |
| the same, three-way (one binary twice) | 0a7086c | 12 | 6.669 s | 6.661 s, 6.619 s | -0.35%, -0.90% |
| boot, JIT | fe306ee | 30 | 0.048 s | 0.048 s | +0.10% |
| the same | 61045df | 30 | 0.047 s | 0.046 s | -1.11% |
| the same | 0a7086c | 30 | 0.047 s | 0.046 s | -0.64% |

The interpreter got no slower, and a little faster. With the JIT, the
first version leaned slower by a few tenths of a percent: within the
spread of single runs (about 1 to 2%), but in the same direction in
four sets (head slower in 31 of 47 pairs, the first of each left out).
The bounds check of the review (61045df) did not move it. The cause
is REASONED to be the generic `jit_*` helpers, now compiled in the JIT
crate, reaching `Bus`'s small methods across crates as calls, where
`code_writes` had been a field read. `#[inline]` on the small
`impl Memory for Bus` methods (0a7086c) removed the lean in the
three-way set (slower in 9 of 20). A JIT boot is mostly start-up
(assembling shell.s), so it checks that, not the compiled paths.

### 2026-12-13 · A global's integer initializer is canonical in its width (#156)

An integer whose width is not a whole number of bytes, initialised
negative in a global, loaded with bits set above its width: `@g =
global i20 -1`, loaded and zero-extended, gave 16,777,215, not
1,048,575.

- **Cause** (TRACED): the `(Const::Int(v), Ty::Int(_))` arm of `bytes`
  (ll/lower.rs) wrote `v` sign-extended across all of the type's bytes.
  A register holds a narrow integer unsigned in its own width and a
  load does not mask, so the bits above the width reached the value.
  A store of the same value writes the canonical form, so only a
  global's initializer disagreed.
- **Fix:** the arm now takes the width and writes each byte masked to
  the bits of the type that fall in it: canonical in the width, zeros
  above, two's complement below. It is one rule for every width, so it
  also covers past 128 bits, where the i128 value is sign-extended and
  the old code left the bytes above an odd width set. The load stays
  unmasked: the data and a store now agree. Whole-byte widths keep the
  value a load sees, but their padding bytes change (TRACED): `i24 -1`
  went from 255, 255, 255, 255 to 255, 255, 255, 0, and an i200 has
  bytes 25 to 31 zero.
- **Reach:** two places write an integer into data (TRACED): the
  `Const::Int` arm, and the address fallback below it (see Address
  initializers). A struct or array initializer goes through them field
  by field, vector constants are refused in the parser (ir.rs, "vector
  constants are not supported"), and a constant used as a value,
  `const_int` and `wide::const_limbs`, is already canonical per limb,
  so those needed nothing. Pointers and floats take other arms. i128
  is unchanged; so is what a load sees of a whole-byte width.
- **Tests** (tests/odd_width_global.rs), run at 5ea1122 by exit code:
  red are i4 to i31 and i33 to i63 (the two review tests); an
  `{ i8, i20, i33 }` struct, a `[3 x i12]` array and a packed
  `<{ i4, i9 }>` with negative fields (the aggregate path writes
  through the same arm); i130 and i150 past 128 bits (the whole-byte
  i200 held); i65 to i128; and i20 and i44 with values other than -1.
  Green on both sides is the positive past-128 case, which pins the
  sign extension below 128 and the zeros above it.
- **Address initializers:** `@g = global i20 ptrtoint (ptr @y to i20)`
  wrote all the address's bytes, the same fault from another arm: the
  fallback of `bytes` that emits an address as `u / div % 256`. It now
  takes `% 2^k` on the byte that holds the width's top bits and 0 above
  (a test reads back the low 20 and 4 bits of an address 0xDA5A5 past
  a 2^20 boundary, red before). Pointers and integers of 32 bits or
  more keep their values; for widths 33 to 63 the bytes above the
  width are now a literal 0 rather than an expression that came to 0.
- **Output:** MEASURED on trylobite 9a1d1df, release builds of detrytus
  at 5ea1122 and at the address fix's commit: trykern.s, fsd-rust.s
  and ipd-rust.s are byte for byte the same (no odd-width globals, as the issue said),
  and so are all 64 programs at f78ddea, compared one by one (Granny's
  review; the program cache pairs, plus four .dti translated directly).
  The address fix was measured again on the three .s files, and on the
  disk image, whose data blocks 2 to 240 are identical (the programs,
  inline ones aside). The images are not compared whole: two builds of
  5ea1122 differ in their metadata blocks, and inline programs (spin,
  fail) live in B-tree leaves. Benchmark and boot step counts were not
  run, since no assembly changed.

### 2026-12-13 · `--device-latency`, rounds mode (#114)

The rounds half of "Parallel harts: the contract before the code",
item 5: `run --device-latency realistic|none`, and `debug` takes it too.
Parallel mode's half waits for its own stages. Labels as above:
**MEASURED**, **TRACED**, **REASONED**.

1. **One enum, one decision.** `DeviceLatency { Realistic, Dropped }`
   in rust/core/src/latency.rs, default `Realistic`, parsed from the
   words `realistic` and `none`. `DeviceLatency::rounds(realistic)`
   (since #192 PR 4, `block(base, count)` and `send(base, len)`, which
   also pick the mode's figures)
   returns the stated rounds or 1, and both delay sites use it: the
   block command's `done_at` and the send's (TRACED: bus.rs
   `start_transfer`, `start_send`). The variant is `Dropped`, not
   `None`, so a glob import cannot shadow `Option::None`. Its own
   module, not bus.rs, because parallel mode's memory will read it too
   and bus.rs is rounds mode's `Memory`.
2. **A field, set as `--clock` is.** `Bus.latency`, `Realistic` in
   `Bus::with_harts`, so every constructor (the tests, the conformance
   runner, the WebAssembly module) keeps the default with no signature
   change; `run` sets it after building the machine. `debug` takes the
   flag and `restart` re-applies it, as it does `clock`; the two now
   travel as one `Timing` pair because `Debugger::new` would otherwise
   pass clippy's argument limit. The flag needs no `--disk` or `--net`
   (accepted and unused, as `--clock` is without a reader); a bad or
   missing value is a usage error.
3. **The link poll is not device latency.** `POLL_ROUNDS` stays 1,000
   (the owner's decision): `none` covers a command and a send, so a
   loopback round trip still waits for the next look at the link, and
   "shows only the machine's own cost" is true of a disk, not of
   loopback traffic (TRACED: bus.rs `advance_net`). platform.md says so.
4. **Why #103's rejection does not apply.** #103 refused instant devices
   *for live runs*: a live run would then behave unlike an `--input` one
   and lose the overlap a kernel is built around ("Device latency stays
   as specified", above). `none` is opt-in and the default is
   unchanged, so a live run is exactly what it was unless someone asks;
   `none` is a switch for tests and benchmarks, like `--clock`
   (REASONED). It also does not speed up `--live`: #103 already skips a
   device wait without pacing, so `none` changes only what the guest
   sees, not host time (TRACED: machine.rs `skip_idle_time`).
5. **A command finishes in the next round, so the issuing hart never
   sees BUSY.** `done_at` is the round after the store; `advance` runs
   before any hart's step in a round, so the same hart's next STATUS
   read already says done. Only a hart later in that round's order can
   read BUSY. MEASURED: conformance/devices/block.toml and net.toml, the
   `none` cases, read DONE straight after the COMMAND store and the
   rounds around a command are the 4 instructions between two reads of
   `time`, against 1,104 and 124 at the stated latency. The consequence
   is a use: a driver that registers its waiter after issuing the
   command, or asserts BUSY, is hidden by the 100 rounds or more of
   `realistic` and found by `none` (REASONED; platform.md says so).
   trylobite's block and net drivers are the thing to check before it
   runs `none`; nothing in trylobite changes at the default.
6. **The idle skip lost a command finishing in the next round
   (found here, fixed).** `skip_idle_time` kept the disk's wake only if
   `done_at - 1 > now`, where the send's `send_wake` is clamped to
   `now`. A machine whose every hart began to wait in the round just
   before the command finishes, with a later timer due, found no wake
   of its own, skipped to the timer, and the command finished there.
   MEASURED: a counted loop that puts `wfi` in that round (pad 1 of a
   sweep) ran the interrupt handler at round 5,013 instead of 1,123,
   and the same program with the fix runs it at the due round
   (rust/cli/tests/idle_skip.rs; red, then green). It was reachable at
   the default latency, not only under `none`. `Bus::block_wake` is now
   the send's clamp, so the two devices decide it one way. Under `none`
   it is not reachable: the issuing hart runs a store in the round
   before the finish, so not every hart can be waiting (REASONED; the
   second test in the file runs the same program under `none` and pins
   only that the interrupt comes at due + 1, before the loop).
   The same root cause had two more effects, both gone now (Granny's
   review, TRACED): with only a link attached, the skip went to the
   next poll, which also finished the command late; with nothing asked
   for and no link, it woke every hart and set `stalled`, so `--live`
   waited up to `LIVE_WAIT`. And a `wfi` poller with no interrupt
   enabled now wakes one round later (`done_at` + 1) than it did.
7. **Determinism.** `done_at = now + 1` is a function of the round
   count, like the stated formulas. The lockstep harness runs the DMA
   program under `none`, batched against single rounds, interpreted and
   compiled, and they agree. It passed on its first run, so I checked
   what it can see: with `fast_rounds` ignoring `Bus::next_event` the
   realistic DMA test fails and the `none` one does not (MEASURED). In
   DMA the instruction before each COMMAND store is never a device
   access, so the batch runs up to the store and the next round
   (where the command finishes) is a single one. When the instruction
   before is a device access, only `next_event` keeps the batch from
   spanning the completion: a second test stores LIST again right
   before each COMMAND, and it fails with `next_event` ignored and
   passes at head (MEASURED).
8. **Goldens.** `disk.s` under `none` takes 24 steps, against 2,224 at
   `realistic` (MEASURED). The flag is in the usage text, which
   rewrites the usage block in the 18 golden transcripts (15 in run.toml,
   2 in tc.toml, 1 in debug.toml): an exact two-line replacement, no
   other line of an existing case changed.
9. **The default is unchanged.** With `realistic`, every existing
   conformance case, golden and test passes untouched apart from the
   usage text (MEASURED: cargo test across the workspace). At trylobite
   9a1d1df (a scratch clone, since removed), with release builds of
   origin/main 8a665da and of this branch after merging #159:
   `make benchmark` counts 162,241,403 steps on the branch, the
   recorded figure, and boot to the prompt (`detrytus run --disk
   disk.img --no-jit --stats --clock 1767225600 --seed 1958 <
   /dev/null`) counts 783,875 steps on both, the recorded figure
   (MEASURED). So the idle-skip fix moved no step there.

### 2026-12-13 · Binary in the core: a direction, not a settlement

This records a stance and the tension around it, not a decision. It is
here so that the site's page on the history of the ISA can cite it.

- **The direction.** The core instruction set is meant to stay as
  ternary as possible (the owner, 2026-12-08). Binary support is a
  concession to a binary world, not part of the machine's identity.
- **Where that held.** Binary floating point went to a coprocessor on
  the bus rather than into the ISA ("Binary floating point as a
  coprocessor on the bus", above).
- **Where it gave way.** Binary has been in the core in small measure
  since 0.2, as the bit operations of `docs/isa.md` 7.6. Then 0.14
  added binary loads and stores, and 0.15 block operations, each on a
  measured cost to Trylobite ("Binary loads and stores (ISA 0.14)" and
  "Block operations and binary loads (ISA 0.15)", above).
- **Not settled.** Where binary operations belong (in the core, on a
  coprocessor on the bus, or nowhere) is contested, and that part of
  the ISA is being experimented with. A proposal for more binary
  instructions should present that trade-off and measure first; it
  does not follow from 0.14 and 0.15 that the next one belongs in the
  core.

### 2026-12-13 · ISA 0.18: atomics are RAM-only, `sc` may fail on another physical word (#114, stage 2)

Two rules, the first PR of stage 2. Eelco approved both.

1. **A4: an `sc` may fail when it reaches a physical word other than
   the one its `lr` reserved** (isa.md 7.9). Rounds mode keeps storing
   to the new word, which a "may" allows; parallel mode fails it, as one
   compare-and-swap of the reserved word. This closes stage 1's open
   question (above): both modes now conform, with no change to rounds
   behaviour. The `Memory::store_conditional` docs say so.
2. **A5: `lr`, `sc` and every AMO (`cas` too) are RAM-only.** On a
   device page or the boot page each raises an access fault, cause +3,
   the one cause loads and stores share (isa.rs `ACCESS_FAULT`, TRACED),
   before anything is read or written. `wrs` touches no memory and
   cannot fault. An `sc` that fails never faults; one whose reservation
   holds but whose word is not RAM does (the check comes before the
   physical-word comparison, so parallel mode need not choose).

**Why.** The packed RAM of stage 2 keeps an epoch lane beside each word;
MMIO has none, so a reservation there could not see a device's own change
and an `sc` could not be one compare-and-swap of the physical word
(REASONED). A4 follows from that CAS: it compares the physical word.

**What rounds mode did before** (TRACED: bus.rs `load_reserved`, `update`,
`store_conditional`, hart.rs; the cpu/atomics.toml cases show it, MEASURED
as the red run):
- Device page (console input, FPU page): `lr` read the device (console
  input lost its character) and reserved it; an AMO or `cas` read then
  wrote it, both device side effects; `sc` wrote it if the reservation
  held. No fault.
- Boot page: `lr` read and reserved it (no fault). An AMO or `cas` read,
  then faulted on the write (page 0 refuses stores), so those already
  faulted before changing anything; `sc` faulted on the write if a
  reservation held.

**What changed.** `Bus::atomic_word`, one check, called first in `update`,
`load_reserved` and (when the reservation holds) `store_conditional`.
Tests, red first (MEASURED, exit 101): 15 of 21 conformance cases in
conformance/cpu/atomics.toml (`lr` and each AMO and `cas` on console
input, the FPU page and the boot page; console input is read back as 97
after the fault, so no side effect) and 3 of 5 core tests in
rust/core/tests/atomics_ram_only.rs (the `sc` after a moved address is
there, at the `Memory` level; a failing `sc` there and in
cli/tests/reservations.rs never faults). The 6 boot-page AMO and `cas`
cases were already green, as traced.

**trylobite check** (read only, scratch worktree of origin/main 9a1d1df,
since removed; TRACED by grep, not run): the only `lr`, `sc`, AMO and
`wrs` in its assembly are `klock_take` and `klock_give`
(kernel/lock.s), on `klock`, in kernel data page 1 (P_KDATA, RAM). Rust
atomics (trystd, httpd, sh, telnet, tests) are statics, heap and stack in
user RAM; nothing maps a device page to an atomic. No use of atomics on
MMIO or the boot page, so no behaviour change reaches it. Not checked by
running its boot against this branch.

**Decision (Eelco, after review): a failing `sc` never faults, in both
modes.** The rule covers page faults and access faults alike: an `sc`
without its reservation fails without translating its address, so
isa.md 7.9 states it as normative. Parallel mode checks its reservation
against the physical word `lr` recorded before translating
(platform.md Reservations). The CLI test that held this as a rounds
detail moved to conformance (paging/atomics_mapped.toml, four cases);
a translate-first mutant of the hart's `sc` makes two of them fail
(MEASURED, exit 101, reverted). The device-page case guards the
bus-level order instead and is held by the core test
`an_sc_that_fails_never_faults`: a mutant that checks RAM before the
reservation fails that test, not the conformance case (MEASURED). Review
also added end-to-end cases through the hart (an AMO on a mapped device
page reports the virtual address; an `sc` whose word moved onto a device
page faults) and a rounds-only test of an `sc` whose word moved to other
RAM, which stores there (cli/tests/reservations.rs).

**Goldens** are unchanged (MEASURED: cargo test --workspace).

### 2026-12-13 · The bus is generic over its RAM (#114, stage 2, PR 1)

Stage 2's first PR: a refactor with no change in behaviour, so that the
next can add the packed layout (`PackedRam`) beside rounds mode's under
the same devices. Eelco approved the shape ("as recommended", shape B
of the stage-2 survey). Labels as above: **MEASURED**, **TRACED**,
**REASONED**.

1. **A `Ram` trait, and today's pages behind it as `TryteRam`**
   (rust/core/src/ram.rs). `Bus<R: Ram = TryteRam>` keeps the memory
   map, the region checks (`region`, `is_ram`, `atomic_word`) and the
   devices, and reaches the boot page and RAM only through `R`: every
   hart access, every device's DMA, every loader's `poke`. `TryteRam`
   is the old code moved, method for method: the `i16` pages, the
   reservation table, the decoded-code map and its counters. The
   methods, and why each is there:
   - `get`, `word`: reads, for a hart's load, the page walk, a block
     command's page list and a send's frame;
   - `store`: a hart's store, tryte or word, with the reservation break
     and the code check inside it, because the packed layout clears the
     epoch in the same host access as the store;
   - `update`, `load_reserved`, `store_conditional`: one call each, so
     the packed layout can make each one compare-and-swap;
   - `holds_reservation`, `take_reservation`: the reservation lives in
     the layout (a table here, epoch lanes there);
   - `copy_trytes`, `fill_trytes`, `read_trytes`: the block runs; each
     still refuses a run that is empty or leaves its page, since they
     are safe methods (stage 1's review finding);
   - `poke`: a loader's write, no reservation to break;
   - `dma_page_in`, `dma_page_out`: a block command's whole pages, so
     the page-level code check and the `memcpy` stay as they were;
   - `dma_in`: a received frame, trytes from an address up;
   - `mark_code`, `code_writes`: decoded code;
   - `step`, which is not about RAM: each layout implements it as
     `hart.step(bus)`, so the interpreter is compiled in the core
     (item 6).
   No constructor: `Bus::with_ram` takes the RAM built, by value, since
   stage 3 must build a bus on a RAM others already hold a handle to;
   PackedRam's own constructor will take the page count (a first
   version had `Ram::new(ram_pages)`, changed in review).
   Whether an address is RAM stays the bus's question: a `Ram` is
   handed only boot-page and RAM addresses. The first version broke
   that in two places (found in review): a block command's page list
   was read through the RAM wherever it was, and `Bus::poke` passed
   any address on. Both check the region now (`Bus::backed`): a list
   word elsewhere fails the command, as it read 0 there before, and
   such a poke is dropped. Nothing could read a tryte poked there but
   such a list: the harts' accesses, `peek` and the JIT's pages check
   the region first, and `Bus::trytes` has no caller outside bus.rs
   (TRACED). On a test `Ram` that panics on any other address
   (`OnlyItsOwn`, bus.rs), the two tests of this,
   `a_block_list_off_ram_is_not_looked_up_in_the_ram` and
   `a_poke_off_ram_is_dropped`, fail at c8b90f6 (MEASURED).
   Methods that change memory take `&mut self` and those that look
   take `&self`, but for `read_trytes`: `TryteRam` reads a run through
   a pointer to its page, and getting one allocates an untouched page.
   A layout shared between threads keeps atomics, takes `&self` in its
   own methods and implements the trait for the handle each user
   holds, so the trait does not force interior mutability on
   `TryteRam` (REASONED).
2. **`Machine<R: Ram = TryteRam>`, `Accelerator<R: Ram = TryteRam>`.**
   The default parameter carries every existing user: `Machine::new`,
   `Machine::with_harts`, `Bus::new` and `Bus::with_harts` are in
   `impl Machine` and `impl Bus` (the default), so inference never needs
   to pick a layout; `Machine::<R>::with_ram` and `Bus::<R>::with_ram`,
   given the RAM, are the generic constructors. The CLI, the debugger,
   the WebAssembly module, the conformance runner and the JIT crate's
   code did not change (MEASURED: the diff). Tests did:
   rust/core/tests/memory_runs.rs passes a mutable context (item 4),
   and bus.rs's tests read RAM through `bus.ram` and gained five
   (below and item 1).
3. **The JIT on `TryteRam` only, by type.** `ram_page`,
   `reserved_by_others`, `code_pages` and `reserve` are in `impl Bus`
   (= `Bus<TryteRam>`); `Hart::jit_view` takes `&Bus` and
   `Hart::jit_page` `&mut Bus`, which means that; `Jit` implements
   `Accelerator`, which means `Accelerator<TryteRam>`. A `Machine<R>`
   holds a `Box<dyn Accelerator<R>>`, so a machine on another layout
   cannot be given the JIT: a compile error. The JIT crate's docs hold a
   `compile_fail` example of it beside one that compiles for the
   default; made to compile, the first fails with E0277, "the trait
   bound `Jit: Accelerator<R>` is not satisfied" (MEASURED). Stable
   rustdoc does not check the error code a `compile_fail` names
   (MEASURED: E0308 written there passed), so the pair, not the code,
   is what pins the reason.
4. **`copy_trytes` and `fill_trytes` take `&mut Context`.** The bus
   refuses a run while another hart holds a reservation, so it never
   breaks one in a run; the packed layout will carry the run out and
   clear epochs, and must count that in `ctx.broken` (the survey,
   section 2). A signature change only.
5. **Left for later.** The frame order (rounds publishes RX_STATUS
   before copying the frame, net.rs `next_delivery`): not in this PR.
   No hart runs inside `advance`, so rounds cannot see the order; in
   parallel mode it matters only if a device stores outside the lock a
   hart takes for MMIO, which is stage 3's to decide (REASONED). No
   `walk_read` in `Ram`: the ordering a page walk needs is a parallel
   port's, and stage 3's ports reach the packed RAM directly, not
   through `Bus` (REASONED, from the survey's shape B).
6. **Where the interpreter is compiled, and the wall time.** Generic
   code is compiled in the crate that uses it. With `Machine<R>`
   generic, `Machine::run` and the `Hart::step` it calls were compiled
   in the CLI crate, not the core, and the core's small helpers that
   carry no `#[inline]` (`bus::page_of`, `mmu::page_number`,
   `Hart::record`, `Hart::aligned`, `alu::div_trunc`, ...) became calls
   there, about a tenth of the `sample` profile of a `--no-jit` run
   (MEASURED). `#[inline]` on every `TryteRam` method also made LLVM
   stop inlining `Hart::execute` and `translate` into `Hart::step`
   (MEASURED, profile). The fix (b561c78): `Ram::step`, a non-generic
   method of `TryteRam`'s impl, which `Machine` calls for each step, so
   the interpreter is compiled in the core again, once per layout; and
   the inline attributes back to the bus's at c63e27a, plus one on
   `TryteRam::store` so that it inlines into `Bus::write`, where its
   code was. `#[inline]` on each helper instead also closed most of it
   (MEASURED, about 3% left), but every helper the interpreter calls
   would need one, now and later. Then (73c92ba) `#[inline]` on
   `page_of` and `page_number`: the bus's `Memory` methods are generic,
   so the JIT crate's calls to them are compiled there, and the JIT-mode
   profile showed `page_of` as a call from them (MEASURED).

**Binary-free.** `Ram` has no binary method: binary loads and stores
and `bsum` reach RAM through the tryte-level `get`, `store` and
`read_trytes`, as through `Memory` before. The one binary type at the
interface is the frame's octets, and they stay in the network device's
code in bus.rs, turned into trytes (one octet a tryte, as before) before
`dma_in`; `i16` in `dma_page_in`, `dma_page_out` and `read_trytes` is
the tryte's value type, not a binary unit (TRACED: ram.rs, bus.rs).

**Evidence.** Each commit passes `cargo test --workspace` (524 tests at
c63e27a; 528 at 73c92ba, with the two DMA tests below and two
doctests; 532 after review, with four more in bus.rs), clippy with
`--all-targets -D warnings` and fmt; the WebAssembly build passes
(MEASURED). Conformance and the goldens are unchanged (in the
workspace tests). Every example examples.toml gives, JIT on and off,
prints the same output, step count and exit status as c63e27a (11
cases, both modes, `cmp` of the transcripts; MEASURED at 5566165,
b561c78 and 73c92ba). trylobite 9a1d1df (scratch worktree, since
removed) built with each: `make benchmark` gives 162,241,403 steps, the
boot `detrytus run --disk disk.img --no-jit --stats --clock 1767225600
--seed 1958` gives 783,875 steps and the same console, and trykern.s,
fsd-rust.s and ipd-rust.s are byte-identical (MEASURED, c63e27a,
5566165, b561c78 and 73c92ba). After review the examples were run
again (MEASURED, the same); trylobite was not, as the only change in
behaviour is the region check of a block list and a poke, which acts
only on a list or a loaded tryte off the boot page and RAM.

**Tests first.** The workspace suite did not notice three of five
mutants of the device stores (MEASURED): a block read over decoded code
not counting a code write, and a received frame not breaking
reservations or not hitting decoded code. Two tests in bus.rs pin them
(f707272), pass on c63e27a and fail each mutant for the reason named
(MEASURED). Review found a fourth they missed: a frame breaking
reservations only on the trytes inside its end words
(`break_all(addr + 1, addr + len - 2)`). A third test reserves the words
the frame shares one tryte with; it passes on c63e27a and fails that
mutant (MEASURED).

MEASURED wall time on an Apple A18 Pro, as in stage 1: runs
interleaved, order alternating, only the detrytus process timed, each
on a fresh copy of its disk; "per pair" is the median of each pair's
ratio to c63e27a (IQR in brackets; for 5566165 over all pairs), the
first pair left out.

| workload | build | pairs | c63e27a | this change | per pair | slower |
|---|---|---|---|---|---|---|
| `make benchmark`'s run, JIT | 5566165 | 16 | 3.732 s | 3.881 s | +3.70% (4.1) | 14/15 |
| the same | b561c78 | 21 | 3.802 s | 3.856 s | +1.48% (2.7) | 19/20 |
| the same | 73c92ba | 21 | 3.852 s | 3.871 s | +0.34% (3.2) | 12/20 |
| `--no-jit` | 5566165 | 11 | 6.077 s | 6.488 s | +6.95% (1.9) | 10/10 |
| the same | b561c78 | 15 | 6.125 s | 6.172 s | +0.71% (1.2) | 12/14 |
| the same | 73c92ba | 15 | 6.105 s | 6.169 s | +0.89% (2.5) | 10/14 |
| boot, JIT | 5566165 | 21 | 0.0428 s | 0.0447 s | +3.68% (5.8) | 18/20 |
| the same | b561c78 | 31 | 0.0454 s | 0.0459 s | +0.17% (6.7) | 16/30 |
| the same | 73c92ba | 31 | 0.0439 s | 0.0446 s | +1.67% (4.2) | 21/30 |

Wall time on this laptop drifts with its background load (load
averages of 4 to 11 during these sets), so the same binaries were also
counted with `/usr/bin/time -l`, whose instruction count hardly drifts
(MEASURED: runs of one binary within 0.3%, apart from a few boot runs).
Median of 5 runs (boot: 11), ratio to c63e27a:

| workload | 5566165 | b561c78 | 73c92ba |
|---|---|---|---|
| `--no-jit`, instructions | +10.5% | +0.34% | +0.30% |
| `--no-jit`, cycles | +5.7% | +1.11% | +1.07% |
| JIT, instructions | +5.8% | +0.64% | -0.18% |
| JIT, cycles | +2.1% | +1.10% | +0.58% |
| boot, instructions | +8.5% | +0.30% | +0.21% |
| boot, cycles | +3.0% | +0.18% | -0.84% |

What is left is about 1% on the interpreter (`--no-jit`): 0.3% more
instructions and about 1% more cycles, in both measures. Not fixed, and
only partly explained. The extra instructions are REASONED to be the
calls that are new at 73c92ba, each seen in its disassembly (MEASURED,
`otool`): `Bus`'s `copy_trytes` and `fill_trytes` call `TryteRam`'s,
out of line; `translate` calls `TryteRam::word` for the page walk;
`update` and `store_conditional` call `TryteRam::store` out of line,
`#[inline]` or not; and `Bus`'s generic `Memory` methods have second
copies in the JIT crate. `Bus::read` calling `word` is not new: it
called `Bus::word` at c63e27a. The summed profiles of three runs each
show no function grown beyond the noise (MEASURED). The cycles beyond
the instructions are REASONED to be code layout: 4f81643 (`Bus`
generic, `Machine` not) ran 2.6% slower on `--no-jit` with a profile
shaped like c63e27a's. Keeping `mmu::walk` out of `translate`, as it
was at c63e27a, moved it by 0.15% (MEASURED, not kept). Built with fat
LTO (`CARGO_PROFILE_RELEASE_LTO=fat`, no crate boundary inside the
binary), both commits run `--no-jit` about 5% fewer instructions than
today's release build; this change then retires 0.22% more
instructions than c63e27a, about 70% of the residual, and is no slower
in cycles (MEASURED, 5 runs each). So LTO removes the cycle residual,
not its cause. Eelco has decided: release LTO comes in a PR of its
own.

### 2026-12-13 · Release builds use fat LTO

`[profile.release] lto = "fat"` in the workspace Cargo.toml, which
applies to every member (none has a profile of its own). It makes the
`detrytus` binary about 4 to 5% cheaper in host instructions, and it
makes the binary's speed less dependent on which of the core's helpers
carry `#[inline]`. #114 stage 2 showed that dependence: making the bus
generic over its RAM moved the interpreter's cost with the inline hints
until the interpreter was anchored in the core again.

Why fat LTO saves 5% at c63e27a was not investigated. There the
interpreter is already compiled in the core (`Hart::step::<Bus>` is
instantiated by detrytus_core, MEASURED with `nm`), so the saving is
not the CLI crate calling the core's helpers out of line.

**Measured** at c63e27a on trylobite 9a1d1df: `/usr/bin/time -l`, 5 runs
each, interleaved, medians, ratios against no LTO. The translated
kernel, fsd and ipd are byte-identical for every variant, and step
counts are unchanged (162,241,403 for the benchmark, 783,875 for boot).

| variant | `--no-jit` instr | JIT instr | boot instr | `--no-jit` cycles |
|---|---|---|---|---|
| thin | 1.0002 | 0.9812 | 1.0004 | 0.979 |
| fat | 0.9483 | 0.9639 | 0.9591 | 0.903 |
| fat, `codegen-units = 1` | 0.9941 | 0.9661 | 0.9879 | 1.045 |

Instruction counts were stable to about 0.3% for the benchmark and up to
2.5% for boot. Boot's worst fat run is still below its best run without
LTO. Cycles were noisy (the laptop was loaded; IQR up to 19% of the
median).

**Cost** (MEASURED in review, same toolchain): a clean release build
takes 70 s instead of 63 s. Rebuilding after a core change takes 46 to
48 s instead of 10 to 11 s. Debug builds and `cargo test` are not
affected. Panic behaviour and debug info are unchanged.

**Not the wasm module.** cargo passes no `-C lto` to detrytus-wasm,
because its crate-type mixes `cdylib` with `rlib` (MEASURED with
`cargo build -v`). Its size is unchanged at 593,275 bytes. Changing the
crate-type needs a measurement first.

**trylobite**: once its detrytus.rev moves past this, host instruction
and wall-time comparisons across that bump include about 4 to 5% from
LTO alone. Step counts are unaffected.

**Rejected**: thin LTO (no gain on the interpreter), and fat LTO with
one codegen unit (slower to build and less of a gain; why was not
investigated). Also rejected: hunting helpers that need `#[inline]` one
by one. That is fragile, and it has to be redone whenever a helper is
added.

### 2026-12-13 · Tryst, a native ternary-first language

Rust on detrytus pays a tax on every feature: rustc and LLVM think in
binary, so values arrive as `i64` limbs, `u8` strings and `usize`
fences, and `detrytus ll` spends its effort keeping them faithful. The
owner wants a language of the project's own instead: roughly Rust's
feature set and safety, balanced ternary as its ground, compiled
straight to detrytus, in which trylobite is in time written, its
compiler included. The design is
`docs/superpowers/specs/2026-12-13-native-language-design.md`. The
owner settled:

- **The name is Tryst.**
- **Safety comes from its own checker,** not from host rustc, which
  cannot read the language. Staying valid Rust would have kept rustc as
  the checker, but brought `bool`, `u8` and `usize` semantics back.
- **References cannot be stored,** as in Hylo: parameters are `let`,
  `inout` or `sink`, and a borrow lives at most to the end of the block
  that made it, never in a field or a return, except as a projection a
  function returns of its own parameter. There are no lifetimes. The
  check is about exclusivity and stays local to a function. Rust's
  lifetimes would have ported mechanically but need the largest
  checker; trylobite has 16 structs that carry one.
- **`bool` has two values and `Trit` three.** `if` takes a `bool`; a
  `match` on a `Trit` covers all three cases in one `br3`. Trice's
  three-valued `bool` lets an `if` treat "unknown" as false silently.
- **Strings are trytes:** a non-negative tryte is a code point up to
  9,841, a negative one leads a sequence of two or three for the rest
  of Unicode.
- **No binary in the language.** Binary types are library types over
  builtins, so the binary instructions can leave the ISA without
  changing the language ("Binary in the core", above).
- **A new front end on Trice's back end,** in `rust/tryst/`. Growing
  Trice into it would break the leaves written in Trice; generating
  Tryst from Rust is kept only as a porting aid.

### 2026-12-13 · Tryst reads in words, not sigils

The owner finds signatures such as Rust's `get<Q>(&self, k: &Q) ->
Option<&V>` hard to read: five ideas in one line, three of them spelt
`&`, and `<` `>` doubling as comparisons. Tryst takes one rule, words
over sigils and one meaning per symbol (`docs/tryst.md` 12.1), and the
owner adopted its four consequences:

- No `&` in types or signatures: a parameter is a borrow by default,
  `inout` and `sink` name the other modes, and `&` is only `tmin`.
- Generics take square brackets, `Option[V]`, so `<` and `>` are only
  comparisons.
- A function that returns a borrow names its source, `-> Option[V]
  from self`, which tells the reader where the result lives and gives
  the checker the same fact without lifetimes.
- An `inout` argument is written `inout x` at the call, not `&mut x`.

The same signature reads `fn get[Q](self, key: Q) -> Option[V] from
self`.

### 2026-12-13 · `PackedRam`, and `run --ram packed` (#114, stage 2, PR 2)

Stage 2's second PR: parallel mode's RAM layout, run in rounds mode as
a diagnostic. Threads come in stage 3. Eelco approved the design (the
stage-2 survey) and decisions A1 to A3 and A6. Labels as above:
**MEASURED**, **TRACED**, **REASONED**.

1. **The layout** (rust/core/src/packed.rs). Each word is one host
   `AtomicU64`. Bits 0..15, 15..30 and 30..45 hold trytes `a - 1`, `a`
   and `a + 1` in two's complement. Bits 45..64 hold the reservation
   epoch, 0 for none. All-zero bits are the zero word with no epoch,
   so a page comes from a zeroed allocation. Pages are allocated on
   first write. They are found through a two-level directory sized to
   `ram_pages`: chunks of 3^9 page pointers, each installed by
   compare-and-swap, and the loser frees its own. A page past
   `ram_pages` panics before the directory is indexed. The RAM reports
   its count (`Ram::ram_pages`), and `Bus::with_ram` refuses a RAM
   built for another count. That is Granny's PR 1 follow-up (d1862e5);
   `a_ram_of_another_size_is_refused` failed before it (MEASURED). A
   page is 6,561 words, 52,488 bytes, against `TryteRam`'s 39,366, plus
   832 bytes of decoded-code marks (REASONED, arithmetic).
2. **Reservations.**
   - `lr` of a word with no epoch puts in a fresh one by
     compare-and-swap. On a word that has one, it takes that one (A1,
     adopt).
   - The hart keeps the word's physical address and the host word `lr`
     left, trytes and epoch, in its `Context` (`reserved`), beside the
     count of fresh epochs it has made (`epochs`, A3).
   - `sc` is one strong compare-and-swap from that host word to the new
     trytes with no epoch. It fails at once if it reaches another
     physical word.
   - Every store clears the epoch in the same host access. A tryte
     store does this by a compare-and-swap loop on its word, and a word
     store by a plain store. Block runs, block reads and received
     frames clear epochs the same way.
   - AMOs and `cas` are compare-and-swap loops on the word.
   - Hart h's n-th fresh epoch is `1 + (h + 364) + 729 n`, n modulo 719
     (A2: 19 bits; the largest is 524,151). No two harts make the same
     epoch, and a hart's own come round after 719 of them. The count is
     in the hart's `Context` while it runs (A3), and the machine keeps
     it for the hart's number when the hart stops, which every unplug
     goes through, and gives it back when the hart starts
     (`Machine::keep_epochs`), so a
     restart or a replug does not begin the count again. The ABA case
     the survey accepted with adoption remains: it needs the installing
     hart to make 719 fresh epochs inside another hart's `lr`/`sc`
     window, restarts and replugs included, with the value back as it
     was (docs/platform.md, Reservations).
3. **Decoded code.** Each page has a bitmap, one bit a word, tagged
   with the RAM's count of code writes when it was last cleared. A
   store to a marked word bumps the count, which makes every page's
   marks stale at once. With one thread that is `TryteRam`'s "count
   it, forget every mark" (REASONED). The seeded comparison (item 6)
   checks the two counts agree after every access (MEASURED).
4. **Rounds mode on it gives what `TryteRam` gives.** The exceptions
   are the two places isa.md 7.9 lets an `sc` fail and only
   `PackedRam` takes the leave: after the reserving hart's own store
   to the word, and on a word a page table change moved
   (reservations.rs pins the second). `ctx.broken` counts more on
   `PackedRam`: any cleared epoch, and every successful `sc`, since
   another hart may share the epoch. That can only end a batch of
   rounds sooner, and steps and outcomes are unchanged on every suite
   and program run (MEASURED, below). A block run `TryteRam` declines
   (over decoded code, or while another hart holds a reservation)
   `PackedRam` carries out, as `Memory::copy_trytes` allows.
5. **`run --ram tryte|packed` (A6), and the JIT.** `--ram packed`
   without `--no-jit` is a usage error (exit 2). The JIT compiles
   accesses to `TryteRam`'s pages and cannot run on `PackedRam` (a
   compile error, PR 1, item 3). Of the two choices, refusing beats
   turning the JIT off with a note. The diagnostic is meant to compare
   like with like, and a quiet switch would leave a timing or a
   transcript that is not what was asked for, with only stderr to say
   so (REASONED). `run` is generic over the layout (`run_on`). `debug`
   and the WebAssembly module stay on `TryteRam`.
6. **Tests.**
   - The conformance runner runs every case on both layouts. Each run
     must pass, and the two must end alike: outcome with steps,
     console, ring and checks.
   - Lockstep runs interpreted on `PackedRam` too (batched against
     single rounds) and must end where `TryteRam` does. pace.rs and
     idle_skip.rs run on both layouts.
   - rust/core/tests/ram_layouts.rs drives both layouts with the same
     seeded accesses by seven harts (200 seeds, 2,000 accesses each). It
     compares every read, `lr`, `sc`, held reservation, code-write
     count and tryte.
   - packed.rs has 21 unit tests: the lanes, the epochs, adoption,
     every kind of store breaking, the directory and the page bound.
   - Each new test was seen to fail first, against a mutant of
     packed.rs (MEASURED). So was each two-layout comparison:
     conformance on a mutant whose `lr` never puts an epoch in,
     lockstep on one whose `holds_reservation` ignores the epoch,
     `ram_layouts` on three.
   - One mutant is equivalent in one thread: an `sc` that checks the
     epoch and not the trytes, since any store clears the epoch. The
     address check in `sc` looked equivalent too, as the
     compare-and-swap fails anyway unless the same bits recur in the
     other word. A test now builds that case, after 719 epochs.
   - `Hart::context` is new and public, so a tool can ask either
     layout whether a hart's reservation holds.
7. **Left to stage 3** (REASONED).
   - A word store learns whether it cleared an epoch from a separate
     load before the store. That is exact in rounds mode, but not
     under threads. An atomic swap would make it exact, and the plain
     store is what keeps a store free. Stage 3 decides how a store
     tells waiters, and with it whether `broken` survives.
   - Likewise the decoded-code check follows the store, as a separate
     load.
   - Orderings are Relaxed for plain accesses and SeqCst for `lr`,
     `sc` and AMOs. Stage 3 settles them with the fences (platform.md,
     Fences).

**Binary-free.** Lanes, epochs, host words and the `u64` in
`Context::reserved` are the host's representation of trytes and
reservations, not the machine's. No instruction, CSR or register sees
them, a tryte is still a value of 9 trits, and `--ram` changes no
result a program can observe beyond what 7.9 already allows (TRACED:
packed.rs is reached only through `Ram`). platform.md says so.

**A regression this found, and its fix** (4040b32). With a second
interpreter in the binary, `Machine<PackedRam>` for `--ram packed`,
LLVM stopped inlining `Hart::take_interrupt`, which every step calls.
It no longer had a single caller. `TryteRam`'s interpreter then ran
5.6% more instructions and 8% more cycles with `--no-jit` (MEASURED:
the commits before the CLI change, and that change with the packed
branch removed, match or beat 978d9ff; `nm` and `sample` show
`take_interrupt` out of line at 13% of samples). `#[inline]` did not
bring it back (MEASURED). `#[inline(always)]` on the whole function did
for instructions, but cost 2.4% in cycles by itself (MEASURED, against
the same tree without a packed machine). The fix forces inline only
the per-step part, whether any ring may have an interrupt pending,
and moves the rest to a cold function. That is cheaper than 978d9ff,
which inlined all of it. A new test checks the split against the whole
computation over enables, pending trits, timers, lines, delegation,
ring and status; five mutants of the check, two of which the suite had
let through (a doorbell alone, ring 0 alone), fail it (MEASURED).

**Evidence.** Every commit passes fmt, clippy `--workspace
--all-targets -D warnings` and `cargo test --workspace` (557 tests at
4040b32). The WebAssembly build passes with the rustup stable
toolchain (MEASURED). The eleven example cases give the same output,
step count and exit status on `--ram tryte --no-jit` and `--ram packed
--no-jit` (`cmp`; MEASURED). On trylobite 9a1d1df (a scratch worktree,
since removed), boot gives 783,875 steps and `make benchmark`'s run
162,241,403 on both layouts, with the same console, in every run below
(MEASURED). trylobite's disk image differs between two builds with the
same binary, so images were not compared; every run used one image.

MEASURED on an Apple A18 Pro, LTO against LTO (978d9ff), the method of
PR 1 (load averages 4 to 5). Wall time: per-pair ratio, first pair
left out (IQR in brackets).

| workload | pairs | 978d9ff | 4040b32 | per pair | slower |
|---|---|---|---|---|---|
| `make benchmark`'s run, JIT | 15 | 3.734 s | 3.742 s | +0.05% (4.8) | 7/14 |
| the same, `--no-jit` | 10 | 5.843 s | 5.527 s | -5.16% (2.2) | 0/9 |
| boot, JIT | 20 | 0.0420 s | 0.0408 s | -2.73% (3.6) | 2/19 |

`/usr/bin/time -l`, medians of 5 runs (boot 11), ratio to 978d9ff:

| workload | instructions | cycles |
|---|---|---|
| `--no-jit` | 0.9436 | 0.9629 |
| JIT | 0.9793 | 1.0166 (IQR 15% of the median) |
| boot | 0.9583 | 0.9717 |

The cost of the layout itself, 4040b32 `--ram packed --no-jit` against
`--no-jit` on the same binary, per pair: the benchmark +4.28% (3.3),
slower in 9 of 9 pairs, 5.512 s against 5.718 s; boot +1.96% (3.0),
slower in 16 of 19. That is a tryte store's compare-and-swap, the
directory's two loads and the lane shifts, in one thread (REASONED,
not profiled).

**Review fixes** (Granny, 710554d, 8f103e1, 30b6cca).
- A restarted hart counted its epochs from 0 again, since
  `Hart::start` builds a fresh `Context`. It could then put back the
  host word a sharing hart's `lr` saw, and that hart's `sc` succeeded
  after another hart's store. Two conformance cases, a restart and an
  unplug with a replug, failed on `PackedRam` (MEASURED). The count
  stays in the `Context` while the hart runs (A3). The machine keeps
  the last count for each hart number when the hart stops, and seeds
  the `Context` with it when the hart starts. A hart goes absent only
  by stopping, so that one save covers unplugs too (TRACED); a third
  case unplugs a hart while it runs, and without the save all three
  cases fail (MEASURED). A carried count on `start` alone would miss
  the unplug.
- An `sc` of the value already there must break a sharer's
  reservation; only the epoch tells it from no store. The suite let a
  mutant through whose `sc` kept the epoch. sc_same_value.rs and
  `ram_layouts`, now with a third of its `sc`s storing the current
  value, both fail it (MEASURED).
- `PackedRam` stored a width-1 value or a fill's tryte without
  reducing it to the low tryte, against `Ram::store`'s contract. It
  reduces it now. The cost on `--ram packed --no-jit`, `time -l`
  against the tree before: instructions +0.08% on the benchmark, +0.12%
  on boot, with cycles within noise (MEASURED).
- At 30b6cca, `--no-jit` on `TryteRam` runs 0.9998 of 935c9b2's
  instructions on the benchmark and 1.0002 on boot, medians of 5 and
  11 runs (MEASURED). trylobite 9a1d1df, in a fresh scratch worktree,
  gives 787,452 boot steps and 162,696,091 benchmark steps on both
  layouts and both binaries. The difference is the detrytus that
  built the image: that one was built by trylobite's pinned detrytus
  (da5c615, older code generators) instead of the binary under test.
  Built by 30b6cca it boots in 783,875 steps again, and no binary in
  this PR changes the count on a given image (MEASURED, review).

### 2026-12-13 · Aggregate results come back in memory

abi.md 2.3 had rules for results of one word and of two, and for
"larger" ones in memory the caller provides, but did not say where a
struct, enum or array of one or two words goes. Tryst's lowering needed
an answer, so abi.md 2.3 proposed one, which the owner accepted after
stage 1: an aggregate result, whatever its size, is written to memory
the caller provides, its address a hidden first argument ahead of a
method's receiver.

- **One rule, matching the arguments.** abi.md 2.2 passes every struct,
  enum or array argument as a pointer to a copy, whatever its size. The
  same for results gives an aggregate one form wherever it goes, the
  memory layout of abi.md 1, and code written in assembly reads it the
  same way in either direction.
- **Why not registers for small ones.** A struct of three trytes is one
  word of memory, but not one value: putting it in `a0` means packing
  its trytes into a register and unpacking them on the other side, a
  second layout to keep in step with the first, and a size threshold
  that a field added later crosses silently, changing the ABI of every
  function that returns the struct. A fieldless enum, a lone tag, would
  be the strongest case for a register; it stays in memory too, so the
  rule has no exceptions. That costs a store and a load per small
  result, which can be revisited if a measurement shows it matters.
- **What it does not cover.** A compiler that has split a value into
  scalars returns scalars: rustc's IR returns a small Rust struct or
  tuple as one or two scalars, which `detrytus ll` returns in `a0` and
  `a1` (rust.md, Calls and frames). Trice returns no struct values yet
  (trice.md 11); its functions return pointers to structs, which are
  scalars.

### 2026-12-13 · Tryst stage 1, built and proven

Stage 1 of Tryst (`docs/tryst.md`, `rust/tryst/`, `detrytus tryst`) is
done: the core language, `unsafe` and builtins, and the move and
exclusivity checkers, compiled by a new front end onto Trice's back end.
Labels as above: **MEASURED**, **TRACED**, **REASONED**.

1. **A string character is one tryte or two, never three.** The design
   said "two or three" and left the layout to the spec. A character up
   to 9,841 is its own tryte. Above that, `c' = c - 9,842` goes as a
   lead `-(1 + c' / 9,842)` and a tail `c' % 9,842`. The largest code
   point, U+10FFFF, gives a lead of -113, so a lead in -1 to -113 always
   suffices and the space for a third tryte is never needed (REASONED).
   The two-tryte form has one rule for boundaries: a tryte starts a
   character exactly when it is the first or the one before it is not
   negative. Decoding takes no look-ahead beyond the next tryte, and
   `tryst_panic` and `putc` need only that. A three-tryte form would
   have bought no code points and cost a second rule.
2. **The proof is trynum's behaviour, not its code.** trynum is
   written in Rust: `u8` buffers, closures, `Option`, `checked_*`,
   `i128`. Stage 1 has none of them (they are stages 2 and 3). A
   line-by-line port would have meant leaving most of the crate out, or
   putting stage 2 and 3 features into stage 1. So the proof
   re-expresses what trynum promises as Tryst: its model tests (Word,
   Tryte, DWord, Trit, spellings), `floats.txt` unchanged, and
   `decimal.rs`'s shortest round-trip printing. Where the Rust used
   something stage 1 lacks, the Tryst test says so in its comments
   (the `Option` returning `checked_*` methods, binary integer types
   and `i128` are left out). `binary.rs` waits for stage 2, where
   generics and `Option` exist. The figures: 4,733 `floats.txt` cases
   all checked (2,874 through Tryst operators, 1,051 through `extern
   fn` shims, 808 `show` lines character for character), the model
   tests at about 40M emulator steps and `show` at about 28M over 5
   images, and 7 deliberate breaks of the compiler or the port each
   turned a test red (MEASURED). No compiler bug surfaced in the port;
   the reviews of the compiler found and closed its bugs before it.
   The 1,051 shim cases have since moved onto builtins, so every case
   now goes through Tryst itself ("Tryst float builtins", below).
3. **Exclusivity is checked from stage 1.** The design put the
   exclusivity checker in stage 2. It is in stage 1: `inout` and
   `sink` are in the language from the first function, and a borrow
   that is not checked in stage 1 would be a rule that programs written
   in stage 1 break and stage 2 then has to refuse (REASONED). The
   checker is local to a function (`exclusive.rs`, reading `flow.rs`'s
   graph, as `moves.rs` does), so it needed no generics.
4. **Four decisions of how stage 1 behaves.**
   - `let x = place` of a non-`Copy` type moves, as in Rust. Only
     slices and matches on a borrowed place make block-local borrows.
   - Arithmetic wraps in every build. **The overflow trap in test
     builds is deferred to stage 2.**
   - A panic ends its line with a newline, as a console expects.
   - The parser caps an expression's depth at 1,000, and the pipeline
     runs on a thread with a 256 MB reserved stack so a debug build
     passes that depth (detrytus #164 remains for the long-lived fix).

**Proposals awaiting the owner**

- abi.md 2.3, aggregate results in caller memory (its entry above).
- **Builtins for `sqrt`, `fma`, `min`, `max`, `class`, `towr` and
  reading a Word's bits as a Float.** Tryst has none, so 1,051 of the
  `floats.txt` cases (sqrt 108, fma 231, min 316, max 316, class 20,
  towr 60) run through `extern fn` shims of one instruction each. They
  test the emulator and the `extern fn` Float ABI, not a Tryst
  operator. This is a language change, so it is the owner's call.
  The owner approved it the same day ("Tryst float builtins", below).
- Whether `detrytus ll` should return the struct-return address in `a0`
  (found while lowering struct returns, as the abi.md 2.3 proposal does
  for Tryst).

The owner settled these and the staging after the stage ("Tryst stage
1's open items, settled", below).

**Deferred**

- The room for code and data is 32.8k trytes (between page 2 and the
  stack reserve in `start.s`), which is why `show` runs as 5 images.
  Stage 2's memory map decides it.
- Aggregate-valued `if`, `match` and block expressions and whole
  assignments make an extra copy, and an enum `match` tests tags arm by
  arm (a jump table or a `br3` tree later). Performance, stage 2.
- A `br3` with a far `Trit` arm fails loudly instead of branching
  through a jump island.
- Stack depth in debug builds (#164), as above.

### 2026-12-13 · Tryst float builtins

Tryst stage 1 had no way to take a square root, `fma`, `fmin`, `fmax`
or `fclass` of a `Float`, to round one to the nearest `Word`, or to
read a word's trits as a float. The proof's 1,051 `floats.txt` cases
for those reached the machine through `extern fn` shims in
`rust/tryst/tests/trynum/floats.s`, so they tested the emulator and the
`extern fn` ABI rather than Tryst. The owner approved builtins for
them (`docs/tryst.md` 0.2, section 9):

- **One instruction each, named after it**, as every builtin is, so
  isa.md 7.11 is their manual: `fsqrt`, `fma`, `fmin`, `fmax`,
  `fclass`, and `fround` for `fcvt.i.f` (nearest, ties toward zero,
  saturating), against `as Word`'s truncation. All round to nearest.
- **Not overloaded.** `builtin::min` stays a `Word`'s and `fmin` is
  the float's, so each builtin keeps one signature and the checker one
  rule for it. Overloading `min`, `max` and `abs` on the argument's type
  was rejected for that reason.
- **`trits` and `float` are builtins, not a reinterpreting cast.** A
  cast form (a second `as`, or a new keyword) would be new syntax for
  one pair of types; a builtin needs none. Both emit nothing (the move
  coalesces away) and need no `unsafe`, since every word is some float.

The proof now has no shims: `floats.s` is gone, and all 4,733 cases
pass with every case through Tryst. Without a call per operation the
case runs took fewer steps, sqrt 7,268 to 4,566, fma 22,641 to 12,931,
min and max 25,743 to 15,309 each, and add 28,813 to 18,682 (every
case reads its operands through `float`); `show` and the model are
about the same (MEASURED).

### 2026-12-13 · Tryst stage 1's open items, settled

The stage 1 entry above left four proposals for the owner. The float
builtins were settled in the entry before this one. The other three
were settled together:

- **Aggregate results stay in memory.** abi.md 2.3 is kept as proposed:
  a struct, enum or array result, whatever its size, comes back in
  memory the caller provides. The cost of a store and a load per small
  result is accepted until a measurement says otherwise.
- **The hidden result address is not handed back.** 2.3 first said the
  address comes back in `a0`. `detrytus ll` never did that, and no
  caller, Tryst's or ll's, read it. Rather than make ll add a move that
  nothing uses, 2.3 now says the callee need not hand it back and the
  caller may not rely on `a0` after the call, as RISC-V's ABI says of
  its own. abi.md goes to 0.3 for it; no code changes.
- **The move and exclusivity checkers are stage 1.** The design first
  put exclusivity in stage 2; stage 1 built both checkers, and the
  spec's staging, edited in #168 to say so, is confirmed.

### 2026-12-13 · Threads on one `PackedRam` (#114, stage 2, PR 3)

Stage 2's third PR: stress tests that race host threads on one
`PackedRam` (survey item 5). Six show on any multicore host what
parallel mode will rely on: no lost tryte update, no torn word, exact
atomic counts, exclusion, a reservation that every store breaks, and
pages installed once. A seventh pins a property of this layout that
parallel mode must not rely on, and says so. Labels: **MEASURED**,
**TRACED**, **REASONED**.

1. **A handle threads share** (5a575cc). `Ram` takes `&mut self`, and
   every `PackedRam` operation needs only `&self` (TRACED), so the
   operations moved to `&self` methods (`shared_` and the trait's
   name). `Ram` is implemented on `PackedRam` and on `Arc<PackedRam>`
   by the same delegation (the `ram_through` macro), and each thread
   holds its own clone. There is no new type, and `PackedRam`'s API and
   rounds mode are unchanged. PR 1 said a layout shared between threads
   "implements the trait for the handle each user holds"; this is
   that, and stage 3's direction. The packed.rs unit tests go through
   `Ram`, as before: with the trait's names the inherent methods
   shadowed it, which clippy caught as unused `mut`s. `Ram::step` on
   `Arc<PackedRam>` compiles a third copy of the interpreter into the
   core; nothing calls it yet, and fat LTO strips it from the CLI
   (REASONED, review).
2. **The tests** (rust/core/tests/packed_threads.rs). They use std
   threads only, each a hart with its own `Context`, started together.
   Counts are fixed, so what a test asserts does not depend on how the
   threads interleave; only how likely a broken layout is to be caught
   does. A hart that waits on another does so for at most 20 seconds,
   which only turns a hang into a failure.
   1. Three harts store neighbouring trytes of one word, by store,
      fill, poke and copy. Before each store, each finds its tryte as
      it left it (#115's obligation, above: a tryte store is an atomic
      update of its word).
   2. A writer alternates a word between two whose trytes all differ,
      by word store and swap. Two readers, by load and by `lr`, see one
      or the other, never a mix (an aligned word is single-copy atomic,
      isa.md 5.5).
   3. An `lr`/`sc` counter and an `amoadd` counter on neighbouring
      words sum exactly. The `lr`/`sc` retries are bounded in time.
   4. A lock taken by `cas` and given back by swap lets one hart in at
      a time: an owner check, and a counter added to by plain load and
      store. A broken `cas` can store 1 over a release and leave the
      lock held by no hart; the wait is bounded in time. The plain
      accesses are ordered by the lock only because `update` is
      SeqCst (below).
   5. A store between `lr` and `sc` breaks the reservation, even one of
      the value already there. Hart 1 stores the word's own value, by
      word store, tryte store, copy, fill and poke in runs of 50 of a
      kind, and adds 1 to a host `AtomicU64` after each. Hart 0, 2,000
      times: `lr`, read the count by adding 0, wait until it is up by
      two, `sc`, which must fail. Both are SeqCst read-modify-writes,
      so hart 1's next add synchronizes with hart 0's read and hart 0's
      last read with hart 1's add: the store before the second add
      happens after the `lr` and before the `sc` in C11's terms
      (REASONED), whatever the timing, and the test rests on nothing
      about how the RAM orders its accesses.
   6. Harts that first touch a page together keep their stores (from
      the review): four harts store, behind a barrier, each to its own
      word of an untouched page, 300 pages, then every store is
      checked. It covers the directory's install race (`installed`).
   7. A block run covering a whole word stores it in one host store: a
      writer copies the two words of test 2 in turn and the readers see
      one or the other. This is `PackedRam`'s property, not the
      machine's. isa.md 5.5 makes a block operation single-copy atomic
      per tryte only, so parallel mode and programs may not rely on
      it; the test keeps the layout's whole-word path one store.
3. **Each test seen to fail** against a broken packed.rs, not kept as
   code (MEASURED; the debug build, as CI runs it; every row against
   the seven tests, c87acad, except the install row, against cb2919f):

   | broken variant | fails | runs |
   |---|---|---|
   | a tryte store as load, mask, store | 1 | 5 of 5 |
   | an aligned word store as three tryte stores (added) | 2 | 5 of 5 |
   | an update as load then store (added) | 3, 4 | 5 of 5 |
   | `sc` as load, compare, store (added) | 3 | 5 of 5 |
   | `sc` that never succeeds (added) | 3, at the bound, 20.4 s | 2 of 2 |
   | `sc` as a value compare-and-swap | 5 | 5 of 5 |
   | a block store (copy, fill) that keeps the epoch | 5 | 5 of 5 |
   | the directory installed by a plain store (review) | 6 | 20 of 20 |
   | a whole-word run stored lane by lane (added) | 7 | 5 of 5 |
   | every copy refused (review) | 1, 5, 7, none hangs | 5 of 5 |
   | `update` Relaxed instead of SeqCst (review) | none | 0 of 5 |

   The survey listed the first, the sixth and the seventh rows; the
   others are there because none of those reaches the rest of the
   tests. Before test 6 only test 1 could see the install variant,
   about once in 15 (review); the review's own rerun, 20 runs at
   a6c9e58, failed test 6 17 times and no other test. The refused copies are the review's
   check that a writer that panics no longer leaves its readers
   waiting: before the `Stopped` guard in test 2's writer, the run hung
   (review).
4. **Why tests 1 to 4 cannot see a value-CAS `sc` or a store that
   keeps the epoch** (REASONED, and MEASURED: both passed all four, 5
   of 5 runs). A value compare-and-swap is correct wherever a counter
   or a lock needs it (platform.md:394, Reservations): a counter's new
   value depends only on its old one, and a store that keeps the epoch
   differs from a correct one only when it writes the value already
   there. Only an `sc` after a store of the same value can tell, which
   is test 5. Test 5 first stored the kinds in turn, one store each. A
   window then rarely held only copies and fills, and the block-store
   variant passed 5 of 5 (MEASURED). Runs of one kind fixed that.
5. **For stage 3: `update`'s ordering** (REASONED). `PackedRam`'s AMOs
   are SeqCst, stronger than the ISA (an AMO orders other accesses only
   with `aq`, `rl` or a fence, isa.md 5.5). Test 4 assumes it: its
   plain accesses inside the lock are ordered by the `cas` and the swap
   only because `update` is SeqCst. A Relaxed `update` passes all seven
   tests (MEASURED, above), so no test catches the change. Relaxing it
   in stage 3 must come with the fences that `aq` and `rl` map to
   (platform.md, Fences), and test 4 must then take and give back its
   lock as a program would, with them.
6. **CI** (REASONED). The x86-64 job runs these as they are. What
   they assert never depends on timing, but whether a broken layout is
   caught does: it needs the threads to run at once, and a runner with
   fewer cores than this Mac interleaves them less. A regression could
   then fail there only some of the time, so a single green CI run
   does not prove the atomics right. x86's TSO hides weak-ordering
   bugs, but stage 2 has no fences to get wrong (the survey).

**Evidence.** Every commit passes fmt, clippy `--workspace --all-targets
-D warnings` and `cargo test --workspace` (567 tests at c87acad). The
WebAssembly build passes with rustup's stable toolchain, with no `cfg`:
the threads are in a test, and `Arc` and `AtomicU64` build for wasm32
(MEASURED). On this arm64 Mac (Apple A18 Pro), the debug build, load
average 4: 20 runs of the test binary, all passing, 0.23 to 0.37 s each;
each test alone, 3 runs: 0.09 to 0.10 s (1), 0.06 to 0.07 s (2), 0.07 to
0.36 s (3), 0.06 s (4), 0.15 to 0.18 s (7), and under 0.01 s (5, 6)
(MEASURED). The cost of the handle, `time -l` against 80d2d03 on
trylobite 9a1d1df (a scratch worktree, since removed), medians of 5
benchmark runs and 11 boot runs: `--no-jit` on `TryteRam` runs 0.9996
and 0.9994 of the instructions; `--ram packed` runs 1.0061 and 1.0227 of
`TryteRam`'s, where 80d2d03 gives 1.0046 and 1.0224, inside the runs'
spread. Steps are the same in every run (MEASURED). The battery ran flat
mid-session (load average 34): every timing above was taken again after
it.

**Miri** (survey item 6; not in CI). Eelco approved installing nightly
with Miri into ~/.rustup (`rustup toolchain install nightly --profile
minimal --component miri`, then `rust-src`, which Miri needs); the
default toolchain stays stable. Toolchain: rustc and Miri
1.102.0-nightly (fb83c26bd, 2026-12-12), with Miri's default checks
(Stacked Borrows, preemption, weak-memory emulation). Every run after
the first had a hard limit of 20 minutes. MEASURED:

- `cargo miri test -p detrytus-core packed -- --skip
  epochs_are_never_zero --skip copies_and_fills_match_tryte_ram`: 20
  of packed.rs's 22 unit tests pass, in 239 s, with no undefined
  behaviour, the directory's allocation and installs included.
- `cargo miri test -p detrytus-core --test packed_threads`: all seven
  thread tests pass, in 53 s. Under `cfg(miri)` each count is cut to
  the tens (`miri_or`); the thread structure and every assertion are
  as on a normal build.
- Skipped: the packed.rs unit test
  `epochs_are_never_zero_never_another_harts_and_come_round_after_719`:
  729 x 719 inserts into a `HashSet`, arithmetic Miri adds nothing to.
  Its first run sat three hours and was killed.
- Skipped, and open: `copies_and_fills_match_tryte_ram` finds undefined
  behaviour in `TryteRam`, not in `PackedRam`. `TryteRam::copy_trytes`
  (ram.rs) takes the source page's pointer from `page_ptr`, then calls
  `page_ptr` again for the target; on the same page its `page_mut`
  makes a new `&mut` to the page, and the source pointer, read after
  it, is no longer valid. Stacked Borrows reports the read in
  `copy_nonoverlapping` (ram.rs:501), Tree Borrows the one in the
  overlapping loop (ram.rs:508). The same code was in hart/block_ops.rs
  from the ISA 0.15 block operations (df9e71b, 2026-12-05), then in
  bus.rs (097b9ca), until PR 1 moved it here (4f81643; TRACED); this PR does not touch it. Reported, not fixed here.

### 2026-12-13 · `TryteRam`'s block copy within one page was undefined behaviour

Miri found it while checking `PackedRam` (#114, stage 2, PR 3, #171):
`TryteRam::copy_trytes` took the source page's pointer from `page_ptr`,
then called `page_ptr` again for the target. On the same page the second
call's `page_mut` makes a fresh `&mut` to the page, and the source
pointer, read after it, is no longer valid (Stacked Borrows and Tree
Borrows both report it). The code dates from the ISA 0.15 block
operations (df9e71b, 2026-12-05), in hart/block_ops.rs, then bus.rs
(097b9ca), then ram.rs (4f81643) (TRACED). Native builds gave the right
result (MEASURED: every test passed), but only because the compiler did
not exploit the aliasing; LTO or a newer rustc could (REASONED).

- **The fix:** the target's `page_ptr` first, with its store check, and
  on the same page the source is that one pointer. On another page the
  second `page_ptr` reaches only that page's allocation; inserting a
  new page moves the map's boxes without retagging them, so the target
  pointer stays valid (REASONED), and Miri passes a copy from a new
  page with 1 to 16 pages already present (MEASURED, review's test).
- **The test:** tests/tryte_ram_copy.rs compares in-page copies, apart
  and overlapping, up and down, with a tryte-at-a-time copy, and checks
  a copy onto a page of code is refused with nothing changed, and
  copies from a page not yet allocated. Natively
  it passes before and after; under Miri it failed before the fix with
  the report above and passes after, with Stacked Borrows and Tree
  Borrows (MEASURED; the review saw both fail before the fix; `cargo miri test -p detrytus-core --test
  tryte_ram_copy`, 12 s). Miri is not in CI; this is a hand check.
- **Cost:** one compare of two page numbers per block copy, and a
  `page_ptr` saved on in-page copies (REASONED; not measured).

### 2026-12-13 · Hooks for parallel mode, and marks kept under threads (#114, stage 3, PR 1)

Stage 3's first PR: what parallel mode needs from code rounds mode
runs, with rounds mode unchanged, and the fix of a race in
`PackedRam`'s decoded-code marks. Eelco approved the stage 3 survey
and decisions D1 to D13 as recommended. Labels: **MEASURED**,
**TRACED**, **REASONED**.

1. **Marks lost under threads** (1d52645). `shared_mark_code` checked a
   page's tag against `code_writes`, cleared the bitmap and retagged it
   as separate steps (TRACED, packed.rs). Two harts marking one page
   after a code write could clear each other's fresh bits, and a hart
   that read the count before a concurrent code write could tag the
   page with the older count. A store over the lost word then bumped
   nothing, and a hart could run stale code until some other code
   write; trylobite runs no `fence.i` (REASONED, survey finding 5).
   - The fix: the clear and retag run under one mutex in the RAM,
     which rereads the count, so a page's tag never goes back. A page
     already current takes no lock; its tag load is Acquire, paired
     with the retag's Release, so a bit is set after the clear that
     made the page current (REASONED). A page is cleared once per code
     write; harts that see it stale before the retag each wait on the
     lock once, so it is taken up to harts x pages per code write. It
     is a leaf lock, held for one page's clear (REASONED). One mutex for the RAM, not one a page: a page
     comes from a zeroed allocation, and std does not promise a zeroed
     `Mutex` is valid.
   - A bit set after a later code write cleared the page is a spare
     mark, one code write counted too many; a bit cleared after it was
     set means the count passed what the hart read before decoding
     (hart.rs `fetch` reads it first), so the hart drops its code
     anyway (REASONED).
   - The test, packed_threads.rs
     `marks_made_together_after_a_code_write_are_all_kept`: four harts
     at a spin barrier each mark a word of one page while hart 0 makes
     a code write on another; then hart 0 stores over a word whose
     hart read the count as it still is, a different hart each round
     where it can, and that store must count. Debug build, load
     average 20 to 35 (MEASURED):

     | packed.rs | runs failing | rounds losing a mark, of 20,000 |
     |---|---|---|
     | 45c0172 | 10 of 10 | 60 to 179 |
     | lock, count read before it | 10 of 10 | 18,915 to 19,791 |
     | the fix | 0 of 20 | 0 |

     A test run takes 0.14 to 0.6 s, longer while the host is loaded.
     The Acquire on the fast path was not seen to fail as Relaxed:
     the review's Relaxed mutant passed 20 of 20 natively and 32 of 32
     Miri seeds (MEASURED). Under Miri, at its cut count, the test
     also passed the unfixed code on all 32 seeds, so the Miri run
     checks for undefined behaviour only, not the race (MEASURED).
2. **Hooks** (bb3a537). `Memory` gains `fence(pred, succ)`,
   `fence_i() -> bool` (whether the hart drops its decoded code) and
   `time(cached)`, which `csr_op` calls for `time` and `timeh`. On
   `Bus` they are inlined no-ops: no barrier, false, the hart's copy.
   `Hart::system` and `csr_op` take the memory; `fence.vm` calls
   `fence` with every set (`isa::FENCE_ALL`, now shared with the
   assembler and disassembler). `can_wake` takes any `Memory`; a const
   assert keeps `Hart` `Send`. Only `Bus` implements the hooks until
   the `Port` (PR 2), so they are exercised as no-ops only.
3. **A regression this found, and its fix.** Generic, `Hart::system`
   was inlined; `execute` then no longer inlined into `step`, and
   `make benchmark`'s run with `--no-jit` took 3.2% more instructions
   and 6.5% more cycles (MEASURED, two pairs). `system` is
   `#[inline(never)]`, as it was out of line before. `step<Bus>` is
   then 3,530 instructions with the same calls as 45c0172's, but for
   `system`, which LTO folds with its `PackedRam` copy (MEASURED,
   `otool`). `take_interrupt` stays inlined in both (MEASURED, `nm`).
   The `Port`'s interpreter copy (survey risk 4.5) will need the same
   check.
4. **The link poll** (b14b91f). `advance` polled the link when `now`
   was a multiple of `POLL_ROUNDS`, which host microseconds will
   almost never be. `advance_devices(poll)` does `advance`'s work with
   the poll decided by the caller, and `advance` passes the same test
   as before. The survey proposed three functions (finish the send,
   poll, deliver); one with a flag keeps their order in one place,
   and its `false` is the untimed part the survey's "advance on touch"
   needs (REASONED). A test checks both; it failed with the flag
   ignored and with `advance` always polling (MEASURED).

**Evidence** (MEASURED, at b14b91f). fmt, clippy `--workspace
--all-targets -D warnings` and `cargo test --workspace` pass, each by
its own exit status; the tests include conformance on both RAM
layouts and the goldens. The WebAssembly build passes with rustup's
stable toolchain. Every example (11 runs: `harts` with 3 harts and 1,
`net` on `--net loop`, `echo` with input; `--seed 1958 --clock
1767225600`), with the JIT, without it, and on `--ram packed
--no-jit`, prints the same output, step count and exit status as
45c0172 (`cmp`, 33 of 33).

trylobite 9a1d1df (a scratch worktree, since removed), its image built
by this PR's binary: boot (`run --disk`, the boot ROM, `--no-jit
--stats --seed 1958 --clock 1767225600`, stdin /dev/null) 783,875
steps and `make benchmark`'s run 162,241,403 on both binaries, every
run, with the same console. `run shell.s --disk` instead boots in
779,085 steps on both: it skips the boot ROM.

`/usr/bin/time -l`, release builds (fat LTO), runs interleaved with
45c0172, order alternating, load average 4 to 16; this PR's
instructions against 45c0172's, median of per-pair ratios [range]:

| workload | pairs | instructions | pairs higher |
|---|---|---|---|
| boot, `--no-jit` | 11 | 0.9994 [0.9957..1.0021] | 4 |
| `make benchmark`'s run, `--no-jit` | 5 | 1.0021 [0.9992..1.0032] | 4 |
| the same, JIT | 5 | 1.0004 [0.9997..1.0015] | 3 |
| boot, `--ram packed --no-jit` | 11 | 0.9942 [0.9893..0.9965] | 0 |
| benchmark, `--ram packed --no-jit` | 3 | 0.9926 [0.9926..0.9930] | 0 |

Cycles in those sets came out 6 to 12% higher on the benchmark, but
not from the code: a byte-identical copy of 45c0172's binary, run in
the same rotation, took 6% more cycles than the original in 4 of 4
rounds, at the same instructions, while this PR's matched the original
in 3 of 4 (MEASURED). Other work shared the host throughout; wall time
and cycles from this session do not separate the builds.

### 2026-12-14 · A hart plugged in again while it leaves is kept

trylobite#178: `run --plug` for a hart whose removal was still waiting
for it to stop did nothing. `add` refuses a hart that is not absent, a
leaving hart is still running, and `apply_hotplug` ignores the answer,
so no event came and the hart was gone for good once it stopped. The
kernel was never told.

- **The plug waits for the stop.** `add` on a running hart with a
  removal pending marks it (`plug_waiting`) and answers true. When the
  hart stops itself it stays present, STATE 0, with a fresh slot as a
  new `add` gives, and the kind +1 event is queued then. The kernel
  starts it as it starts any added hart; trylobite needs no change.
- **Not a cancelled removal.** Cancelling would have the kernel learn
  of the plug while the hart may already be inside its leave, past the
  point where clearing its mark helps; a stop then left a hart nobody
  restarts. Deferring keeps one order: removal, stop, then addition.
- **The last word wins.** A second removal before the stop withdraws
  the waiting plug, and the hart goes. A second plug while one waits is
  refused, as a plug of a hart that is there.
- The events say what happened, in order: removal requested, then added
  once stopped. Nothing is reported as lost.

**Tests.** `harts::tests`: a plug while removal waits gives no event
until the stop, then STATE 0 and the added event; a second removal
withdraws it and the hart goes absent. Both failed before the change.

### 2026-12-14 · Harts on host threads, through a Port (#114, stage 3, PR 2)

Stage 3's second PR: `Parallel` (rust/parallel/, the crate
`detrytus-parallel`), a machine
whose running harts each step on a host thread of their own, over one
shared `PackedRam`, with the machine's devices behind one lock. No
device thread (PR 3) and no `run --threads` (PR 4) yet. The design is
the approved survey's (P-A, T-A, W-A, D6, D9, D10). Labels:
**MEASURED**, **TRACED**, **REASONED**.

1. **The Port** (rust/parallel/src/port.rs). Each hart thread's `Memory` is a
   `Port`: a `Bus<Arc<PackedRam>>` of its own, whose RAM is everyone's
   and whose only live device is the hart's own floating point
   coprocessor, plus the one `Mutex` on the machine's bus. An access
   that `is_memory` allows (RAM, the boot page for a load, the
   coprocessor) goes to the Port's bus without a lock; every other
   access takes the lock. The atomics and `sc` reuse `Bus`'s RAM-only
   check (`atomic_word`) as they are (TRACED). The page walk loads with
   Acquire (`PackedRam::walk_load`). `fence` maps to a host fence:
   SeqCst for writes or output before reads or input, Release before
   writes and output only, Acquire otherwise; `fence.i` is an Acquire
   fence and the hart drops its decoded code; `time` reads the host
   clock (TRACED). The coprocessor's bank is kept across a stop and a
   restart, as rounds mode's bus keeps it (REASONED: parity, nothing
   in platform.md asks for it).
2. **Signals** (rust/parallel/src/signals.rs). A byte per hart number holds its
   doorbell, its external line and the halt; the thread loads it
   (Relaxed) before every step. Whoever holds the lock sets every
   running hart's lines after each device access and unparks a hart
   whose line rose. A store, AMO, `sc` or block run that clears an
   epoch (`ctx.broken` moved) runs a SeqCst fence and, if any hart
   sleeps in `wrs`, unparks those; the sleeper counts itself in with
   SeqCst and fences before it looks at its reservation, so one of the
   two sees the other (REASONED). A sleeper looks again every 50 us.
3. **Time.** Host microseconds since the run began, read every 256
   steps, on each read of `time`, after any step that retired nothing
   (an unfinished block operation, which keeps isa.md 7.14's page
   bound; a trap; an interrupt) and around each sleep (TRACED).
4. **Starts, stops and the halt.** Under the lock, after any device
   access: a hart whose slot left RUNNING saves its count of epochs,
   drops its reservation and gives back its coprocessor bank, in the
   same critical section as its stop; starts are spawned there with
   the kept count; the lines are set. The first outcome recorded under
   the lock wins, halts every hart (the halt bit, an unpark) and wakes
   the run. A device access after it acts as power-off, so nothing
   observable happens after power-off. When no hart is running the
   run ends with `Ended::AllStopped` (D9: the command will exit 124,
   in PR 4). A hart thread runs under `catch_unwind`; a panic records
   `Ended::Host` with its message and halts the machine. A poisoned
   lock records nothing: the panicking thread's guard does, and a
   record at the lock could come first and win with no message. The
   controller's queue of stops, rounds mode's, is drained under the
   lock, as stops are read from the state.
   The run joins every thread outside the lock and reports the
   outcome, the wall time and instret per hart number, summed over its
   lives (D10) (all TRACED).
5. **Without the device thread**, a device access first moves the
   devices on to host time and polls the link every 1,000 us (D6). A
   timed completion therefore lands only when some hart touches a
   device (REASONED; enough for this PR's tests). A block read or a
   received frame that clears an epoch wakes no `wrs` sleeper; its
   re-check does (REASONED; PR 3's device thread can wake them).
6. **The dead interpreter copy dropped** (dbd66e5). `Ram::step` on
   `Arc<PackedRam>` compiled `Hart::step` for a rounds machine on a
   handle that nothing builds. It now panics, so the core still holds
   three interpreters (`TryteRam`'s, `PackedRam`'s, the Port's), not
   four (TRACED).
7. **Where parallel mode parts from rounds** (REASONED, allowed by
   isa.md and platform.md, Waiting): a `wfi` with nothing enabled, or a
   `wrs` with no deadline that nothing will break, sleeps until
   something wakes it; rounds mode, finding every hart idle, ends such
   a wait at once. A lone hart in `wfi` waiting on a block transfer's
   completion sleeps too, until PR 3's device thread: with no other
   hart to touch a device, nothing lands the completion (item 5).
8. **A crate of its own** (bf4ddac). As a module of the core, parallel
   mode changed how rustc split the core into codegen units and moved
   rounds mode by +0.1% in both modes; kept outside the core, it
   leaves the core's split as it was (MEASURED: the numbers below).
   The core items it needs, crate-private until then, are `pub` and
   `#[doc(hidden)]`, each documented as for detrytus-parallel:
   `Context::hart`, `broken` and `epochs`; `Hart::deadline`,
   `set_lines`, `use_host_entropy`, `set_epochs` and `timer_deadline`;
   `machine::can_wake` and `wake`; `detrytus_core::advance`;
   `Bus::advance_devices`; `PackedRam::walk_load` (TRACED). Methods,
   not fields: no field of the core became `pub`. The count of epochs
   crosses as an opaque `memory::Epochs`: outside the core there are
   only `Epochs::first_life` and counts read from `Context::epochs`, so
   `set_epochs` is never handed a count past the 719 epochs a hart
   has, which would wrap into another hart's epochs and let a stale
   `sc` succeed (review, REASONED). Handing a hart its own latest
   count stays the caller's job: port.rs keeps it at the stop and
   `Shared::start` hands it back, both under the lock. The CLI does not
   use the crate until `run --threads` (PR 4).

**Tests.** rust/parallel/tests/guests.rs (rust/cli/tests/parallel.rs
until bf4ddac) runs guest programs, each bounded
at 20 s of wall time; rust/parallel/src/tests.rs holds the halt's rules, which
no guest can time. Unmutated, 20 of 20 runs of each file pass (debug
build, load average 6 to 9). Each test against a broken variant, 5 runs
(10 for the timing one), debug build (MEASURED):

| test | broken variant | fails |
|---|---|---|
| mailbox wakes `wfi` (examples/harts.s, 3 harts, either order) | no unpark on a rising line | 5 of 5, hang |
| timer wakes `wfi` | a sleep with only a timer parks without a timeout | 5 of 5, hang |
| a store wakes `wrs` (`amoswap` 2 ms after `lr`) | no wake on a cleared epoch, re-check 60 s | 5 of 5, hang |
| a store that clears an epoch wakes a `wrs` sleeper at once (unit, sleeper parks 60 s) | `Signals::cleared` returns at once, re-check kept at 50 us | 5 of 5, 10 s timeout |
| `lr`/`sc` and `amoadd` counters, 3 harts x 20,000 | Port AMO as a read then a write | 5 of 5 |
| the same | Port `sc` as a plain store while held | 5 of 5 |
| one hart's console output keeps its order | console stores sent to the Port's own bus | 5 of 5 |
| an unhandled trap names hart -1 | outcome names hart 0 | 5 of 5 |
| a restart at once reuses no epoch (300 rounds) | epochs not kept | 5 of 5 |
| the same | epochs saved after the step, outside the stop's section | 10 of 10 |
| power-off from hart +1 ends -1 (spinning) and 0 (in `wfi`) | no halt bit | 5 of 5, hang |
| the same | halt bit set, no unpark | 5 of 5, hang |
| every hart stopped ends the run | no check | 5 of 5, hang |
| after the outcome, a device access acts as power-off; the first outcome stands (unit) | no halt check under the lock | 5 of 5 |
| the same | the last outcome wins | 5 of 5 |
| a panicking thread halts the machine (unit) | no `catch_unwind` | 5 of 5, hang |
| a panic under the devices' lock keeps its message (unit) | the poisoned lock records first | 5 of 5 |
| every hart stopped: the queue of stops is empty after it | not drained | 5 of 5 |

The restart test first waited to read STATE stopped, then wrote
CONTROL: two lock acquisitions after the stop, and the late-save
variant passed 5 of 5. Hart 0 now writes CONTROL=1 again and again
(ignored while hart 1 runs), so it waits on the lock as the stop
releases it; the variant then failed 10 of 10, about 10 of 300 rounds
a run (MEASURED). "No output after power-off" needs the moment of
power-off, which no guest can observe, so it is the unit test.

**Evidence** (MEASURED, at 60af9a5 with this entry, and again at
8c3c2ed and 8b16473). fmt, clippy `--workspace --all-targets -D warnings` and
`cargo test --workspace` (875 tests, 877 at 8c3c2ed and 8b16473, conformance on
both layouts and the goldens among them) pass, each by its own exit
status. The WebAssembly build passes with rustup's stable toolchain
with no `cfg`: threads and `Instant` build for wasm32, though the
module never runs this code. Every example (11 runs: `harts` with 3
harts and 1, `net` on `--net loop`, `echo` with input; `--seed 1958
--clock 1767225600`), with the JIT, without it, and on `--ram packed
--no-jit`, prints the same output, steps and exit status as 6951b30
(`cmp`, 33 of 33, at all three). Under Miri (the nightly above,
8b16473): the crate's 4 unit tests pass in 41 s and packed_threads.rs's
8 in 58 s, with no undefined behaviour. The 9 guest tests do not fit
Miri: with isolation (the assembler reads the working directory) they
stop at once; without it, 8 of 9 exceed their 20 s wall bound and
fail on it, in 668 s, with no undefined behaviour
reported.

trylobite 9a1d1df (a scratch worktree, since removed), its image built
by this PR's binary: boot (`run --disk`, the boot ROM, `--stats --seed
1958 --clock 1767225600`, stdin /dev/null) 783,875 steps and `make
benchmark`'s run 162,241,403 on both binaries, in every run and mode
below, with the same console.

`/usr/bin/time -l`, release builds, interleaved with 6951b30, order
alternating, load average 10 to 25; this PR's instructions against
6951b30's, median of per-pair ratios [range]:

| workload | pairs | instructions | pairs higher |
|---|---|---|---|
| boot, `--no-jit` | 11 | 1.0015 [0.9964..1.0064] | 9 |
| boot, JIT | 11 | 1.0006 [0.9948..1.0102] | 6 |
| boot, `--ram packed --no-jit` | 11 | 0.9985 [0.9921..1.0020] | 5 |
| benchmark, `--no-jit` | 5 | 1.0008 [1.0006..1.0024] | 5 |
| benchmark, JIT | 5 | 1.0027 [1.0012..1.0040] | 5 |
| the same, again | 5 | 1.0025 [1.0006..1.0043] | 5 |
| benchmark, `--ram packed --no-jit` | 5 | 0.9993 [0.9990..1.0007] | 1 |
| benchmark, JIT, 6951b30 against a copy of itself | 5 | 0.9995 [0.9975..1.0020] | 1 |

Those runs (at 6a7946e) put the cost on the JIT and blamed the JIT
crate's layout; review showed otherwise. Granny's runs, 10 pairs with
the JIT and 6 without, put both modes at 1.0018 against 6951b30, and
dbd66e5 alone at 1.0000; a build with only `pub mod parallel;` taken
out is 0.9999, and one without `Hart::step::<Port>` is still 1.0017
(MEASURED by her). The cost is the module's presence in the core, in
both modes.

**Where it comes from** (MEASURED unless marked). The release profile
is fat LTO with the default 16 codegen units, and rustc fills those by
module, merging the smallest until 16 are left. The parallel module's
items add units, and the merges come out differently: in 6a7946e
ram.rs shares a unit with fpu.rs and harts.rs, not with block.rs and
irq.rs as in dbd66e5 (`-Zprint-mono-items`). Built with one codegen
unit, 6a7946e and dbd66e5 compile the same code (`objdump`, every
function but one `Arc` drop, which moved crate). With 16, 15 core
functions differ: `Bus::read` (irq's read now inlined, 85
instructions longer), the block runs `TryteRam::copy_trytes`,
`fill_trytes` and the `read_trytes` behind `bsum` and `wsum`, and
`page_of`'s arithmetic, selected as `msub` against `mul` and `sub`,
in `TryteRam::word`, `page_mut` and `walk_read`. That the block runs
and those sites carry the cost is REASONED from what moved it below.

One codegen unit is no fix: 6951b30 itself built so runs the
benchmark at 1.0024 with the JIT and 1.0320 without (6 rounds).
Pinning `InterruptController::read` out of line brought `Bus::read`
back to within 6 instructions of dbd66e5's and moved nothing (1.0020
and 1.0017, 5 rounds); it is not kept.
Making `in_page` and `from_centre` inline (987a4e2), as `page_of`
already is, gives every unit its own copy, and halves the cost. The
hunt stopped there, at its two hours.

Fix round, `/usr/bin/time -l`, release builds, Granny's method (her
trylobite and benchmark image: 162,695,568 steps, boot 783,875, the
same steps and console on every binary and run), the binaries rotated
each round; ratios against 6951b30, median [range], rounds higher
(6a7946e's column from an earlier set of the same session, against
the same 6951b30 binary):

| workload | rounds | 6951b30 copy | 6a7946e | 8c3c2ed |
|---|---|---|---|---|
| benchmark, JIT | 6 | 1.0003 [0.9993..1.0007] 5 | 1.0017 [1.0013..1.0019] 6 | 1.0012 [0.9986..1.0021] 4 |
| benchmark, `--no-jit` | 6 | 1.0001 [0.9995..1.0010] 3 | 1.0017 [1.0015..1.0031] 6 | 1.0011 [1.0001..1.0012] 6 |
| boot, JIT | 6 | 0.9988 [0.9923..1.0007] 2 | 1.0027 [1.0012..1.0051] 6 | 1.0010 [0.9982..1.0033] 4 |
| boot, `--no-jit` | 6 | 1.0000 [0.9974..1.0039] 3 | 1.0008 [0.9946..1.0123] 4 | 0.9995 [0.9979..1.0017] 3 |

With the pin alone on 6a7946e (the same core code as 8c3c2ed but one
JIT-crate copy of `store_conditional`), the benchmark was 1.0009
[1.0005..1.0012] with the JIT and 1.0010 [1.0001..1.0011] without, 5
of 5 higher each. So about 0.1% remains, in both modes, against a
control within 0.05%: not closed. What is left to try is outside
this PR: keep the parallel code out of the core's units (a crate of
its own), hunt more `#[inline]` pins the same way, or accept a
codegen shift of this size whenever a module is added.

**The split** (MEASURED). Eelco chose the crate (item 8, bf4ddac), and
987a4e2's pin is reverted (8b16473): it only made up for the
reshuffle. The CLI binary at 8b16473 holds the same code as dbd66e5's,
function by function (`objdump`, every function, the JIT crate's
included); with the pin kept it would differ in nine, the block runs
among them. LTO is unchanged: the CLI does not link the new crate, and
the profile is the workspace's. trylobite 9a1d1df's images rebuilt by
8b16473's binary: boot 783,875 steps and the benchmark 162,241,403, the
same console, on 6951b30 and 8b16473 in every run below. Ratios
against 6951b30, median [range], rounds higher:

| workload | rounds | 6951b30 copy | 8b16473 |
|---|---|---|---|
| benchmark, JIT | 6 | 1.0001 [0.9988..1.0003] 3 | 1.0005 [0.9996..1.0014] 4 |
| benchmark, JIT, again | 10 | 0.9999 [0.9995..1.0005] 4 | 0.9998 [0.9991..1.0005] 3 |
| benchmark, `--no-jit` | 6 | 1.0000 [0.9998..1.0001] 3 | 0.9998 [0.9996..1.0006] 2 |
| boot, JIT | 6 | 0.9996 [0.9969..1.0017] 2 | 1.0000 [0.9986..1.0045] 3 |
| boot, `--no-jit` | 6 | 1.0004 [0.9978..1.0046] 4 | 0.9998 [0.9976..1.0014] 2 |

dbd66e5 rode along in the second JIT set at 0.9998 [0.9993..1.0004],
4 higher. Within the control: rounds mode is back where 6951b30 left
it.
`take_interrupt` stays inlined (MEASURED: no symbol for it in either
binary). Cycles and wall time were not used: other sessions loaded
the host.

### 2026-12-14 · `detrytus ll` refuses a top-level line that is not LLVM IR

trylobite's kernel build once handed `detrytus ll` the wrong `core-*.ll`
(trylobite #198). A file holding only `this is not IR`, read beside a
kernel's real modules, was taken as an empty module: the kernel built,
5,456 bytes smaller, without the functions that file should have
defined. The reader skipped every top-level line it did not know, so a
file of nothing it knew was no error.

- **Refused: any top-level line that is not one of LLVM's top-level
  forms** (Eelco's choice, over refusing only a file with no IR at
  all). The forms: `define`, `declare`, a global (`@`), a type (`%`),
  metadata (`!`), a comdat (`$`), `source_filename`, `target`,
  `attributes`, `module` (with `module asm(...)`'s indented strings on
  the lines after it, as LLVM now writes them), `uselistorder`. The
  error names the file and the line. A file with none of them (empty,
  or only comments) is refused too. `--prune` reads the same way. This
  also catches two files run together and one cut short, which a
  per-file rule would not.
- **The cost:** a top-level form a later LLVM adds stops every build
  until the list learns it. That is the 2026-11-24 entry's tolerance
  given up at the top level, on purpose: a loud stop on a new LLVM is
  better than a quiet wrong kernel. Within a line, and inside a
  function, the reader stays as tolerant as before.
- **Checked against rustc:** unpruned riscv32 IR from nightly (core,
  compiler_builtins, a crate with `global_asm!`) holds nothing else at
  the top level and prunes to the same bytes as before; stable writes
  `module asm` the same multi-line way.
- **Seen in passing, not changed:** `module asm` (what `global_asm!`
  becomes) is skipped as a line lowering has no use for, so its code
  is dropped without a word. A program that uses `global_asm!` builds
  without it.

### 2026-12-14 · A thread for the devices (#114, stage 3, PR 3)

Stage 3's third PR: parallel mode's devices that take time move on by
themselves, on a thread of their own (decision D-A), and hot-plug works.
The design is the approved survey's (2.5, 2.6, D5, D6). Labels:
**MEASURED**, **TRACED**, **REASONED**.

1. **The device thread** (rust/parallel/src/lib.rs, `serve`). `Parallel`
   spawns it with hart 0. It sleeps (`park_timeout`, or `park` with
   nothing due) until the first of: the block command or send in flight
   finishing (`done_at`), the link's next look if a frame could come,
   the next hot-plug change, a hart to start. It then takes the lock
   and, at `now` in host microseconds, moves the devices on, makes the
   hot-plug changes due, gives each hart started since a thread, sets
   every running hart's lines (waking one whose line rose: a lone hart
   in `wfi` for a block command's interrupt is woken here), and plans
   its next wake (TRACED). The halt unparks it; it ends when it finds
   the outcome recorded. It runs under the same panic guard as a hart
   thread. It never waits for another thread under the lock: a spawn
   does not wait, and the run joins it outside the lock before taking
   the hart threads to join (REASONED, risk 4.1).
2. **Advance on touch** (rust/parallel/src/port.rs). A device access
   first brings the devices and the hot-plug schedule to now
   (`Shared::catch_up`), as before; after the access it does so again
   at the same `now`, which needs no time: a buffer just armed takes a
   frame that waits. A hart the access started goes to the device
   thread. The device thread's planned wake (`Devices::wake_at`) and the
   next thing due (`Devices::next_event`) are both read and written
   under the lock, so the access wakes it only when it brought the
   next thing forward, and no change is missed: an unpark between the
   device thread's unlock and its park makes the park return at once
   (REASONED). A plain field under the lock, not the survey's
   `AtomicI64`: every reader and writer holds the lock already.
3. **Latency in microseconds** (D5). Nothing changes in the core: the
   bus already adds `DeviceLatency::rounds` to its `now`, which is host
   microseconds here, so a block read is 1.1 ms and a send of n octets
   100 + n us; `none` is 1 us (TRACED, and MEASURED as a lower bound by
   the realistic test below). (Superseded 2026-12-18, #192 PR 4:
   parallel mode has figures of its own, 30 us for a one-block command
   and 5 + ⌈(n + 24) / 125⌉ us for a send.)
4. **The link poll** (D6). The core's `Bus::advance_devices(poll)`
   (stage 3, PR 1) already splits the link's look from the rest: with
   `poll` false it finishes the send in flight and fills an armed
   buffer, and rounds mode's `advance` passes its round test
   unchanged. So `advance_net` is not split further and the core is
   untouched by this PR (TRACED). The device thread looks every
   `POLL_ROUNDS` microseconds when a frame could come; whoever brings
   the devices to now looks if that time has passed. (Amended
   2026-12-17, #192 PR 1: parallel mode also looks as each send
   finishes, and a link that announces its frames is looked at only
   then and when it announces.)
5. **`wrs` and DMA.** A block read finishing or a frame put in an armed
   buffer writes RAM without epochs, which clears any reservation
   there. `Devices::advance` says when either happened, and the caller
   then wakes the harts in `wrs` as a store that cleared an epoch does
   (TRACED).
6. **Hot-plug.** `Parallel::schedule` takes rounds mode's `Hotplug`
   changes at host microseconds; the changes are made by
   `Shared::apply_hotplug` as `Machine::apply_hotplug` makes them. Every
   plug adds the hart to the numbers a store may wake from `wrs`
   (`Signals::list`): `add` always leaves the slot present, an absent
   hart arriving stopped and one plugged in again while its removal
   waits (#175) staying, to be announced as added only at its stop
   (TRACED; review found the check for an absent slot after `add` could
   never fail, so it is gone). The list only grows; an absent hart
   watches nothing.
7. **A hook for the console** (`Parallel::run_with`, `Tend`). The
   command's thread keeps the console in PR 4: `run_with` calls its
   closure once the threads are under way, and `Tend::devices` hands it
   the bus under the lock as a hart's access is made: the devices
   brought to now before and after (so a buffer it arms takes a frame
   that waits), then the lines set (console input raises one) and the
   device thread woken if needed; None once the run has ended. The
   closure runs under the same panic guard as the machine's threads: a
   panic records `Ended::Host`, the run joins every thread, and the
   panic then goes on up (review). `run` is `run_with` with nothing to
   do.
8. **Where parallel mode still parts from rounds** (REASONED). A
   command finishes when the device thread or an access gets to it after
   its `done_at`, so late by host scheduling, never early. A frame on
   the loopback link waits up to 1 ms for the link's next look, where
   rounds mode looks every 1,000 rounds (no longer so since #192 PR 1:
   the look follows the send). Disk I/O still runs under the
   lock (survey 2.6, accepted for stage 3).

**Tests.** Guest programs in rust/parallel/tests/guests.rs, each
bounded at 20 s of wall time and asserting only what no schedule can
change: a block write then a read back, each waited for in `wfi` with
no device touched meanwhile, under `--device-latency none` and
`realistic` (the latter at least 2.2 ms of wall time, D5); a loopback
frame that waits 10 ms for a buffer and is taken when one is armed,
then waited for in `wfi`; a hot-plug event waking a hart in `wfi` (at
least 3 ms); plug, removal and the #175 plug while the removal waits,
with the events and the state after the stop, and the hart started
again; console input fed through `run_with` waking a hart in `wfi`.
The hot-plug guest leans on one margin: hart 0 must start hart 1
within 0.5 s of the run's start (removal at 0.5 s, the second plug at
1 s, the stop at 1.5 s; first 50, 100 and 150 ms, widened in review),
and says so in its exit code if the host held it longer. Unit tests
in src/tests.rs, each with a sleeper parked 60 s in `wrs`: a block read landing on its word wakes it; a
frame landing on it wakes it, and is in RAM when the arming access
returns, with no device thread running; a store wakes a hot-plugged
hart. Unmutated, 20 of 20 runs of the crate's tests pass, twice, on a
loaded host. Each test against a broken variant, 5 runs (10 for the
frame), debug build (MEASURED):

| broken variant | test | fails |
|---|---|---|
| an access wakes the device thread only for a start, not an earlier `done_at` | block command wakes `wfi`, none and realistic | 5 of 5 each, hang |
| no catch-up after the access | arming delivers a frame that waits (unit) | 5 of 5 |
| the same | frame waits 10 ms, taken on arming (guest) | 10 of 10, hang |
| no `wrs` wake after DMA | block read wakes a `wrs` sleeper (unit) | 5 of 5 |
| the same | frame lands and wakes a `wrs` sleeper (unit) | 5 of 5 |
| the device thread sets no lines | block command wakes `wfi`, both latencies; hot-plug event wakes `wfi` | 5 of 5 each, hang |
| a plugged-in hart not listed | a store wakes a hot-plugged hart in `wrs` (unit) | 5 of 5 |
| the device thread does not wake for a hot-plug time | hot-plug event wakes `wfi` | 5 of 5, hang |
| `Tend::devices` sets no lines | console input wakes `wfi` | 5 of 5, hang |

The guest frame test first armed 2 ms after the send and caught its
variant 4 of 5: a wake the device thread had planned for the link's
look came late enough, on a loaded host, to deliver the frame after
the arming. At 10 ms it caught it 10 of 10 (MEASURED); the unit test
catches it every time.

**Review round** (Granny, MEASURED by her and again here). With three
behaviours broken the whole suite still passed: no wake for a send's
`done_at`, no wake for the link's look, no catch-up before an access.
Her tests close them: a hart in `wfi` that sends itself a frame over the
loopback link after a block command has left the device thread asleep
with nothing due, so the device thread alone ends the send and looks at
the link; a frame on an outside link that is held back until the hart
has armed its buffer (her version let it come 20 ms after the run
began, which a loaded host could reach before the hart armed: 4 of 5,
so the test's thread now releases it through `run_with` and then leaves
the devices alone); STATUS read after `done_at` with no device thread
(unit). Her fourth test found a panic in `run_with`'s closure left the
machine running (it failed on edba99d, passes now). A last test here
covers `Tend::devices` catching up after its closure: the command's
thread hands in a frame for an armed buffer and touches nothing more.
Unmutated, the crate's tests pass 25 of 25 runs, and 20 of 20
after the last two tests' changes. Against a broken variant,
debug build:

| broken variant | test | fails |
|---|---|---|
| no wake for a send's `done_at` | loopback send and look for a hart in `wfi` | 5 of 5, hang |
| the device thread never plans a look at the link | outside frame for a hart in `wfi` | 10 of 10, hang |
| the same | loopback send and look | 7 of 10 (an access's own look may come after the send) |
| no catch-up before the access | STATUS after `done_at` reads done (unit) | 5 of 5 |
| `run_with`'s closure unguarded | a panic in `run_with` leaves no thread running | 5 of 5 |
| a plug of a hart that is not absent dropped (#175 lost) | plug, removal, plug while it waits | 5 of 5 |
| a plugged-in hart not listed | a store wakes a hot-plugged hart in `wrs` (unit) | 5 of 5 |
| `Tend::devices` does not catch up after its closure | a frame the command's thread hands in fills the buffer | 10 of 10, hang |
| `Tend::devices` sets no lines | the same; console input wakes `wfi` | 5 of 5 each, hang |

**Evidence** (MEASURED). fmt on the touched files, clippy
`--workspace --all-targets -D warnings` and `cargo test --workspace`
(895 tests after review) pass, each by its own exit status; the
WebAssembly build passes with rustup's stable toolchain. Under Miri
(nightly, called directly) the crate's 8 unit tests pass with no
undefined behaviour, as did packed_threads.rs's 8 at edba99d (the core
is unchanged since). The 19 guest tests do not fit Miri, as in PR 2.

Rounds mode cannot have moved: nothing the CLI builds from changed
(`git diff 4ccbbdc` over rust/core, rust/cli, rust/jit, Cargo.toml and
Cargo.lock is empty), cargo rebuilt nothing, and the release binary is
byte for byte 4ccbbdc's (SHA-256 1925ebb0...). On it: every example (33
runs, with and without the JIT and on `--ram packed --no-jit`) prints
the same output, steps and status as 4ccbbdc; trylobite 9a1d1df's
images built by it boot in 783,875 steps and run the benchmark in
162,241,403, the same console in every run. `/usr/bin/time -l`, the two
names for the one binary rotated each round, 4 rounds, so a control
only: instructions, median ratio [range], rounds higher: boot with the
JIT 0.9995 [0.9945..1.0056] 1, without 0.9983 [0.9980..1.0003] 1;
benchmark with the JIT 1.0013 [0.9975..1.0032] 3, without 0.9998
[0.9991..1.0016] 2: the noise of this host under load.

### 2026-12-14 · `run --threads` (#114, stage 3, PR 4)

Stage 3's fourth PR: parallel mode from the command. The design is the
approved survey's (2.8, PR plan item 4, D7 to D11). Labels:
**MEASURED**, **TRACED**, **REASONED**.

1. **The flag** (rust/cli/src/main.rs). `--threads` selects parallel
   mode; `--harts`, `--plug` and `--unplug` keep their meaning. It is
   refused, each as a usage error with a transcript in
   golden/run.toml, with `--max-steps` (D7), `--trace`, `--mix`,
   `--ram tryte`, and without `--no-jit` (D11, as for `--ram packed`).
   To tell `--ram tryte` from the default, `--ram` is now kept as an
   `Option`. The usage line gains `[--threads]`; 22 usage blocks in the
   transcripts change by that line alone (MEASURED, by diff).
2. **A module of its own** (rust/cli/src/threads.rs). `main.rs`'s `run`
   hands a threads run to `threads::run` before anything of rounds
   mode is built, so rounds mode's `run_on` and its loop are as they
   were (TRACED). The setup is rounds mode's, on `Parallel::bus()`:
   the image, the clock, latency, hot-plug, `--input`, console size,
   disk, link and MAC.
3. **The console.** The command's thread keeps it inside `run_with`:
   wait for keys (`Live::take`) while a live console is open, and
   otherwise, with none or once it has closed, for the end
   (`Tend::wait`, then a look at `take` that does not wait, for a new
   size); then under the lock (`Tend::devices`) hand over what was
   typed, closed and the size, and take the output; stop when
   `devices` says the run has ended. Ctrl-] stops the run before
   anything typed with it is handed over. The last output is taken
   from the bus after the run (TRACED). Where rounds mode's loop wakes
   every 1 ms with a link (`LIVE_NET_WAIT`), this one does not: the
   device thread looks at the link (review).
4. **`--input`** (D8). Its bytes are fed before the run, and without a
   live console the console is then closed, as in rounds mode; `--live`
   is not needed (TRACED; a test holds it).
5. **Outcomes.** Exit gives the low byte, as rounds mode; an unhandled
   trap and an unsupported instruction give rounds mode's messages and
   statuses (70, 69). Every hart stopped with nothing powered off gives
   "every hart has stopped" and 124, rounds mode's status at its step
   limit, where such a run would end (D9). Ctrl-] on a live terminal
   gives "stopped" and 130, as rounds mode. A host failure (a panic in
   a machine thread) gives "internal error: ..." and 70, sysexits'
   EX_SOFTWARE (REASONED: rounds mode has no such outcome).
6. **`--stats`** (D10) prints, on exit, `detrytus: W s, exit N, instret
   H:COUNT ...`: the wall time, `exit N` as rounds mode's line has it,
   and each hart number's instructions, summed across its restarts by
   the report. No count of steps, which parallel mode has not.
   trylobite's benchmark finds rounds mode's line by `steps, exit`;
   teaching it this one is trylobite #285's, not this PR's.
7. **Additions to detrytus-parallel**, which the command needed and the
   survey did not list. `Parallel::use_host_entropy`: without `--seed`
   rounds mode reads `entropy` from the host, and parallel mode now
   does too. `Tend::wait(timeout)`: the console's loop without a live
   console waits on the run's end rather than polling. `Tend::stop` and
   `Ended::Stopped`: Ctrl-]. The core changes only in how `PackedRam`'s
   methods are instanced (below).
8. **`debug` and the WebAssembly module** stay rounds only.

**Tests.** rust/cli/tests/threads.rs, each run bounded at 30 s of wall
time: every example case under `--threads --no-jit` against rounds
mode with `--no-jit`, the same status and output but for what the
schedule or the host decides (harts.s' greetings compared as a set,
clock.s' seconds only); every hart stopped gives 124 and the message
(three harts, hart +1 started and printing before it stops: the harts
of `--harts 2` are 0 and -1, so a first version started no one);
`--input` there at the first read and then closed (a program that
waits through empty reads); `--stats` names every hart that ran. In
rust/parallel/tests/guests.rs: `stop` ends a spinning run that `wait`
had said was going on; `wait` returns as the run ends; host entropy
differs between runs where a seed repeats. Ctrl-] was checked by hand
on a pseudo-terminal: "stopped" and 130 in both modes (MEASURED; the
command has no pseudo-terminal in its tests). Each test against a
broken variant, debug build, on a copy of the tree (MEASURED):

| broken variant | test | fails |
|---|---|---|
| the `--threads` refusals not checked | the five refusal transcripts | yes |
| `--ram tryte` not refused | its transcript | yes |
| every hart stopped mapped to status 0 | every hart stopped gives 124 | yes |
| the console not closed after `--input` | `--input` then closed | yes, hang |
| `--input` read but not fed | the same; every example (echo.s) | yes |
| `--stats` drops a hart | `--stats` names every hart | yes |
| the output left after the run not written | every example | yes |
| exit status always 0 | `--input` then closed | yes |
| `Tend::stop` does nothing | `stop` ends a spinning run | yes, hang |
| `Tend::wait` never waits | `wait` returns as the run ends | yes |
| `Tend::wait` ignores the end | the same | yes |
| hart 0 kept on the seeded stream | host entropy differs | yes |

**Rounds mode, with detrytus-parallel now linked** (MEASURED). The
risk was the earlier one: more code in the binary can move the
partitioning of the core's functions. Release builds of ebe5e90 and of
this branch, from paths of the same length, disassembled function by
function with addresses masked: `Hart::step` on the default bus and the
JIT's compiler are unchanged; `Hart::fetch` on the default bus now
calls `Hart::decode` (the decode cache's miss) where ebe5e90 inlined
it, and `Machine::round`, `fast_rounds`, `skip_idle_time`,
`start_and_stop` and `store_conditional` differ by a few instructions.
`Hart::decode` gained callers in the parallel crate's instances, which
is the likely reason it is no longer inlined (REASONED). On the binary:
every example (33 runs, with and without the JIT and on `--ram packed
--no-jit`) prints the same output, steps and status as ebe5e90;
trylobite 9a1d1df's images built by each binary boot in 783,875 steps
and run the benchmark in 162,241,403, the same console. `/usr/bin/time
-l`, ebe5e90 under two names (control) and this branch, rotated each
round, 6 rounds: instructions against ebe5e90, median [range], rounds
higher:

| run | control | this branch |
|---|---|---|
| boot, JIT | 0.9996 [0.9777..1.0034] 3 | 1.0006 [0.9915..1.0033] 4 |
| boot, `--no-jit` | 0.9985 [0.9961..1.0003] 1 | 0.9988 [0.9967..1.0028] 2 |
| benchmark, JIT | 1.0004 [1.0002..1.0006] 6 | 1.0002 [0.9996..1.0007] 4 |
| benchmark, `--no-jit` | 1.0001 [0.9988..1.0015] 3 | 0.9998 [0.9994..1.0007] 3 |

**`--ram packed` moved, and was put back** (MEASURED, cause TRACED).
The same measurement on the benchmark with `--ram packed --no-jit`, 4
rounds: control 1.0002 [0.9995..1.0002], the first commit 1.0073
[1.0067..1.0099], higher in all 4, steps and console unchanged.
`Hart::step` on `Bus<PackedRam>` called `PackedRam::shared_word` and
`shared_mark_code`, and the packed `Machine::round` called
`shared_dma_page_out`, where ebe5e90 inlined them: the `ram_through!`
impl on `Arc<PackedRam>`, which parallel mode's `Port` reaches memory
through, was now linked into the command and was their second caller.

The fix is structural, with no `#[inline]`: every `shared_` method of
`PackedRam` takes a type parameter `H`, otherwise unused, which
`ram_through!` fills with the type it implements `Ram` for
(rust/core/src/packed.rs). Rounds mode's `PackedRam` and the handle
each get an instance of their own, so each instance has one caller
again, as before the command linked the handle's (REASONED).
Disassembled against ebe5e90 (MEASURED): `Hart::step` on
`Bus<PackedRam>` calls none of the three again (3,664 instructions to
ebe5e90's 3,666, 2 differing: where `holds_reservation` is left out of
line, the `Ram` method rather than the `shared_` one it wraps), and the
packed `round` is ebe5e90's length (1,376) and no longer calls
`shared_dma_page_out`. What still differs from ebe5e90, with the
cause (TRACED from each function's calls):

- Rounds mode on the default layout: `Hart::fetch` calls `Hart::decode`
  (the decode cache's miss) rather than inlining it, `Hart::decode`
  having callers in parallel mode's instances now; `Machine::round`,
  `start_and_stop` (both layouts) and `BTreeMap<i64, Hart>::insert`
  drop a `Hart` rather than an `Option<Hart>`, the drop glue shared
  differently; `fast_rounds`, `skip_idle_time`, `store_conditional`
  (both layouts), `Entropy::read`, `Console::read`, `accel::class` and
  a few drop glues differ by register choice and block order, with the
  same calls. `Hart::step` on the default bus and the JIT are
  unchanged.
- `PackedRam`'s bus: `read`, `copy_trytes` and `fill_trytes` call
  `shared_get::<PackedRam>`, the new instance's name, or inline the
  interrupt controller's `read` that ebe5e90 called.
- The command: `main`, `run` and `load_or_boot` (`threads::run` is a
  new caller), `mix::targets`, `write_image`, a `debug` closure, and
  `UserLink`'s `send` and `receive`: register choice and order.

`/usr/bin/time -l` after the fix, ebe5e90 under two names (control)
and this branch, rotated each round, 6 rounds; instructions against
ebe5e90, median [range], rounds higher:

| run | control | this branch |
|---|---|---|
| boot, JIT | 0.9999 [0.9897..1.0014] 2 | 1.0007 [0.9911..1.0021] 4 |
| boot, `--no-jit` | 1.0000 [0.9990..1.0021] 3 | 1.0006 [0.9996..1.0009] 5 |
| benchmark, JIT | 0.9999 [0.9998..1.0002] 2 | 1.0007 [1.0005..1.0011] 6 |
| benchmark, `--no-jit` | 0.9999 [0.9998..1.0003] 2 | 1.0003 [1.0001..1.0008] 6 |
| benchmark, `--ram packed --no-jit` | 0.9999 [0.9996..1.0003] 1 | 1.0004 [1.0000..1.0006] 5 |

The benchmark with the JIT came out above a tight control in all 6, so
it was run again, 6 rounds, against ebe5e90 and the first commit of
this PR: ebe5e90's own runs then spread over 0.2% (60.754 to 60.876
billion), the first commit 1.0001 [0.9989..1.0021], the fix 1.0004
[0.9991..1.0008] 4; without the JIT 1.0002 [0.9998..1.0004] and 1.0003
[0.9996..1.0005] 4. A difference of 0.04% or less, if any, is below
what this host resolves (MEASURED). Steps are unchanged in every run:
boot 783,875, the benchmark 162,241,403, on images each binary built,
the same console; the 33 example runs print the same output, steps
and status as ebe5e90.

**Review round** (Granny). Her findings, each fixed here:

- **A closed live console spun.** Once stdin had ended (Ctrl-D, or the
  end of a piped `--live`), `Live::take` returned at once and the loop
  went round `take` and the devices' lock without a pause. `--live` is
  the default at a terminal, so every session ended by Ctrl-D did this.
  The loop now remembers the close and waits on the run instead (her
  patch). With release builds, stdin at its end (MEASURED, 3 or 4 runs
  each): a guest asleep in `wfi` for 2 s took 1.97 to 1.98 s of user
  time before and 0.00 after; a guest storing 300,000 characters to the
  console took 0.20 to 4.49 s of wall time under `--live` before (0.03
  to 0.04 s without it), and 0.05 to 0.46 s after, 0.05 s in each of 4
  runs interleaved with the old binary, which took 0.32 to 2.39 s.
- **Ctrl-] could lose to the guest.** What was typed with it, and the
  close, reached the machine before the stop, so a guest that powers
  off at the end of its input could end the run first. The stop now
  comes first, as rounds mode stops before it steps again.
- **A wake every 1 ms with a link** (`LIVE_NET_WAIT`) bought nothing:
  `LIVE_WAIT` always.
- **The outcomes had no tests.** How a run's end is told is now a
  function, `told`, unit-tested arm by arm, Ctrl-]'s `Stopped` and a
  host failure included; the unhandled trap's text is one function
  (`unhandled`, main.rs) for both modes. The console's loop is tested
  against a fake run (the `Tending` trait, which `Tend` implements):
  a closed console waits on the run before each look; Ctrl-] stops
  before anything is handed over; with no live console the loop waits
  and takes the output. This covers the loop's handling of Ctrl-];
  spotting the key itself happens only in raw mode (live.rs) and still
  needs a pseudo-terminal (checked by hand).
- **The every-hart-stopped test started no hart** (`--harts 2` gives
  0 and -1); now three harts, hart +1 printing before it stops.
- **Its files were left in the temporary directory**; each test's are
  now removed when it ends.
- **A Miri flake** in `a_thread_that_panics_halts_the_machine` (it
  failed at ebe5e90 too, on Miri's default seed and seeds 1 and 2): its
  panicking thread slept 50 ms for hart 0 to run, which Miri's clock
  does not promise. Hart 0 now stores to a word first and the thread
  waits for the store (her patch). Under Miri it passes on seeds 1 to 5
  and the crate's 8 unit tests pass (MEASURED).

Her tests: a live console whose input ended waits rather than spins
(under `ulimit -t 1`; it failed on 470403d, killed for processor
time); an unhandled trap told as in rounds mode; host entropy reaching
a hart that hart 0 starts (three harts). Each new test against a
broken variant, debug build, on a copy of the tree (MEASURED):

| broken variant | test | fails |
|---|---|---|
| the close not remembered | a closed console waits on the run (unit) | yes |
| the same | a live console whose input ended (CLI) | yes, killed for processor time |
| the stop after the hand-over | Ctrl-] stops before the machine sees more (unit) | yes |
| an exit's status clamped, not its low byte | each way a run ends (unit) | yes |
| a trap told as on hart 0 | the same | yes |
| unsupported, every hart stopped, stopped, host: each status wrong | the same | yes, each |
| threads' trap told in its own words | an unhandled trap as in rounds mode (CLI) | yes |
| hart +1 not started | every hart stopped gives 124 | yes |
| a started hart on the seeded stream | host entropy reaches a started hart | yes |

### 2026-12-14 · The tc scaling tests count steps, not time (#181)

Two of the `abi_time` tests failed on GitHub's runners at 3.20 against
a limit of 3.0 (runs 49184091661 on main and 49263785192 on #180, which
does not touch tc). The pass is linear (#123), so the cause is the
method: the ratio of two CPU times, each the least of 15 runs, moves
with the host (REASONED from the two failures at the same 3.20 on a
pass whose logic did not change; not reproduced locally).

Five tests now count steps and hold the ratio of the counts for
`shape(2n)` over `shape(n)` under 2.2 (2 is linear, 4 quadratic): the
three of abi_time.rs, and in word.rs
`a_chain_of_joins_twice_as_long_takes_about_twice_as_long` and
`a_chain_of_guards_twice_as_long_takes_about_twice_as_long`. Names,
shapes and `check(&abi, n)` are kept; no time is measured or printed,
and the `cfg(unix)` gates went.

- **The counter** is `word::steps`, with `tick`, `add` and `take`. The
  thread-local `usize` and `take` exist only in a test build; in a
  release build `tick` and `add` are empty `inline(always)` functions,
  so the call sites need no `cfg` (MEASURED by review: no counter in
  the release asm). Per thread because tests run in parallel. A field on
  the state was the other choice; it would put a counter in a release
  struct that only tests read (REASONED).
- **The ticks cover what the old timing covered** (TRACED from the
  base versions: the clock ran across all of `word_abi`, and across
  `in_word` and `unsigned`). A first version ticked only three
  worklist loops and lost coverage (review at c7b7475). Now: in
  abi.rs `word_abi`'s table loop, `keepers` (each instruction, global,
  and name taken), `Lower::settle` (setup, the call scan, the writes
  back), `Graph::function` (each instruction twice, each `input`
  edge), `Graph::settle` (pops and edge visits) and `truncated_params`
  (each function, instruction and parameter); in word.rs `closure`
  (setup, users, initial bad joins, pops and users) and `guarded_adds`
  (the add scan, edges, guards, the walk), with `dominators` (each
  block, predecessor and step of the idom climb, each round) and
  `successors` and `reverse_postorder` in lower.rs. A new loop in
  these passes needs its own tick. A count sees loops, not the cost of
  each step: a loop with no tick, or a lookup inside a ticked loop that
  degrades from a map to a scan, goes unseen (REASONED; review's
  `index.get` to `position` mutant in `guarded_adds` passes, as it did
  the old timing test).
- **The counts are linear** (MEASURED, debug build): chain 42,055 at
  1,000 links and 84,055 at 2,000; hub 37,042 and 74,042; mirror
  54,065 and 108,065; joins 32,008 at 2,000 and 64,008 at 4,000;
  guards 36,078 at 200 and 72,078 at 400. Each ratio is 2.00x, and no
  counted part is n log n, so the bound is 2.2.

Each changed test against a quadratic mutant (MEASURED; the other
tests stayed green each time, so each sees its own pass):

| mutant | tests that fail | ratio |
|---|---|---|
| `Graph::settle` re-queues every node on each fall | chain, hub, mirror | 3.99x to 4.00x |
| `closure` takes a pass over all joins per round (#127) | joins | 3.99x |
| `guarded_adds` looks up the whole path from each add (#119) | guards | 3.04x |
| `dominators` walks the blocks in reverse (review's mutant) | guards | 3.94x |
| `keepers` searches `funcs` for each callee | chain, hub, mirror | 3.84x to 3.92x |

The `dominators` mutant passed all five at c7b7475, where the ticks
were fewer; the old timing test failed on it at 4.80x. Unmutated, the
five passed 20 of 20 runs.

`translating_a_function_twice_the_size_takes_about_twice_as_long`
(tests/ll.rs) remains a CPU-time ratio under 3.0: it is an integration
test, which cannot see a `#[cfg(test)]` counter inside the crate, and
it times the whole translation, which has no single worklist to count
(TRACED). It has the same exposure to a busy host; it has not failed on
CI yet, and no issue is filed for it.

### 2026-12-14 · Parallel mode built: docs and acceptance (#114, stage 3, PR 5)

Stage 3's last PR: the docs say parallel mode is built, settle the
contract text the survey (section 5) found stage 3 could not honour as
written, and trylobite is booted under `--threads`. Labels:
**MEASURED**, **TRACED**, **REASONED**.

**Docs.** platform.md, isa.md, README.md, rust.md and AGENTS.md no
longer call parallel mode planned. In platform.md:

1. **Device latency** (survey 5.1, D5). The figures are rounds mode's
   read as microseconds, provisional (superseded 2026-12-18, #192 PR 4,
   by parallel mode's own figures; the look and `none` are unchanged):
   a block command 1,000 +
   100·COUNT us (1,100 for one block), a send 100 + TX_LEN us, a look
   at the link every 1,000 us, and 1 us a command under
   `--device-latency none` (TRACED: block.rs `SETUP_ROUNDS`,
   `ROUNDS_PER_BLOCK`; net.rs `TX_SETUP_ROUNDS`, `POLL_ROUNDS`;
   latency.rs `Dropped` is 1; detrytus-parallel counts them as host
   microseconds). `--device-latency` works in both modes; the "planned"
   half is gone.
2. **The `wrs` wake** (5.2). "By up to the `wrs` timeout" becomes
   "about": a store that clears a reservation's epoch wakes every hart
   in `wrs` (signals.rs `cleared`), and the 50 us look again is a safety
   net for a store that cleared one without waking it (lib.rs
   `RECHECK`). The old text said a plain store wakes nobody, which was
   true only of a store to an unreserved word (TRACED). `park_timeout`
   of 50 us on this host, 2,000 tries, 3 runs, load average about 9:
   minimum 59 to 73 us, median 79 to 80, 99th percentile 86 to 89,
   maximum 185 to 560 (MEASURED); the survey's 66 to 73 was a quieter
   host. Granny's review measured median 66 to 67, 99th percentile 78
   to 133 and maximum 562 to 1,827 (MEASURED, hers), so platform.md
   gives "typically 60 to 90 microseconds, now and then over 1 ms on a
   busy host", none of it a bound.
3. **A block operation's interrupt** (5.3). It is still taken within
   one page of progress: a step that leaves the operation unfinished
   retires nothing, and the hart's thread then reads the clock before
   its next step (TRACED, lib.rs `live`). Otherwise the clock is read
   every 256 steps, so a timer interrupt can be up to 256 steps late,
   and later if the host deschedules the thread. In Granny's review a
   2,000 us timer on a spinning hart was late by median 3 us, 99th
   percentile 17, maximum 22, over 300 runs at load average 6 to 14
   (MEASURED, hers). She measured about 24 steps a microsecond for a
   load/store loop and about 40 for `addi`/`j` (MEASURED, hers), so
   platform.md says "some tens of steps a microsecond" rather than a
   figure.
4. **`time` on every hart** (5.4). A read of `time` reads the host
   clock afresh (port.rs `time`), against one `Instant` taken when the
   run starts, so reads on different harts keep the order of real time
   (TRACED). That this is one clock across the host's cores is assumed,
   not checked (REASONED). isa.md 5.6's wording stands.
5. **Code written at run time** (5.5). Since PR 1's mark fix, "for a
   while" is replaced by what bounds it: another hart drops its code
   at the first fetch that sees the new count of code writes (hart.rs
   `fetch` reads it on each fetch), with no barrier to make that prompt
   and nothing to hold it back; a hart that decoded the word as the
   store landed runs the old instruction until its `fence.i` or a later
   code write (TRACED, REASONED from PR 1's analysis). So does a hart
   that sees the new count before the stored word: the word's store,
   `hit_code`'s `fetch_add` and `fetch`'s load of the count are all
   Relaxed, so nothing orders them, and that hart re-decodes the old
   word and marks it at the new count (TRACED, packed.rs `store_tryte`,
   `hit_code`; hart.rs `fetch`; found by Granny's review).
6. **`--stats`** (5.6, D10): wall time, `exit N`, and `instret` per
   hart number, summed across its starts (TRACED, lib.rs `Report`).
7. **Not live only** (5.7, D8). #114 says "opt-in, live only"; the
   built mode needs neither `--live` nor a terminal. Without a
   terminal, or with `--input`, the console closes after the input; at
   a terminal with no `--input` the console is live, as in rounds mode
   (TRACED, main.rs: `run.live` is set when stdin and stdout are
   terminals and there is no `--input`). platform.md says so and says
   the issue's wording was dropped; the issue is left as written.
8. **Smaller fixes.** The Fences section now says what parallel mode
   does (a host barrier for `fence`, and what `lr`, `sc` and the AMOs
   are on the host; see "The `lr` barrier" below) rather than "today
   ... a no-op", which is rounds mode only. isa.md 7.9's note that the
   `wrs` delay bound "is an open question" points to platform.md
   instead. The table gains a JIT row. Two stale comments
   (rust/parallel/src/lib.rs, rust/core/src/packed.rs) are reworded
   line for line.

**After Granny's review.** Besides the figures in items 2 and 3 and
the wording in items 5 and 7:

- Three `--device-latency` bullets were rounds mode's alone and are now
  marked so, with what parallel mode does: under `none` a command takes
  1 us there (`done_at` is the issue time plus 1), so the issuing hart
  can read BUSY; parallel mode skips no device wait, live or not, so
  `none` shortens them; and the link is looked at every 1,000 us
  (TRACED, lib.rs `Devices::advance`, `POLL_ROUNDS`).
- platform.md no longer cites decisions D5 and D8, which live only in
  the survey; it points here.
- The `wrs` bullet says why the 50 us look again exists: a store that
  covers a whole word loads it and then stores it, in two host
  accesses, so an `lr` landing between the two has its epoch
  overwritten unseen, and nobody is woken (TRACED). Two paths do so:
  packed.rs `shared_store`'s aligned branch, which a plain `sw` takes,
  and `store_run` for each word a block run covers whole.
- Comments in detrytus-parallel, the CLI's threads.rs and their tests
  that cited the survey's decisions D-A, D5, D6, D9 and D10 point here
  or to platform.md instead. The A1 to A3 that packed.rs and two tests
  cite are defined here (#114 stage 2, PR 2), so they stay.
- A guest test, `the_timer_interrupts_a_spinning_hart`, has a hart that
  never reads `time` and never waits take a 2,000 us timer interrupt.
  With the 256-step clock read in lib.rs `live` removed it fails: the
  run never ends and the test gives up at its 20 s bound (MEASURED, in
  a scratch copy).

**The `lr` barrier** (Granny's I3; Eelco chose to fix it here). The
Fences section said `lr`, `sc` and the AMOs "are sequentially
consistent host atomics, which order at least as much as any `aq` or
`rl` asks". For `lr` that was false. `PackedRam`'s `lr` of a word that
already carries an epoch is one `load(SeqCst)`; only a word without one
takes a compare-and-swap (TRACED, packed.rs `shared_load_reserved`). A
SeqCst load does not keep the hart's earlier Relaxed stores before it,
so an `lr` with `rl` broke isa.md 5.5 rule 4. Granny's store-buffering
litmus on `PackedRam` (`store x; lr y` on two threads, both words
reserved first) gave the forbidden both-0 in about 28% of 2,000,000
tries, and none on the compare-and-swap path (MEASURED, hers).

- **The fix.** `Port::load_reserved` runs `fence(SeqCst)` before the
  RAM's `lr`. The `Memory` trait is not told `aq` or `rl`, and widening
  it for this alone would touch every implementation, rounds mode's
  `Bus` included, so every parallel `lr` pays for the barrier (one
  `dmb ish` on arm64). Rounds mode does not go through the Port, and
  core's `PackedRam` is unchanged.
- **The test**, `an_lr_orders_the_harts_earlier_store_before_it`
  (src/tests.rs), runs the litmus through two Ports. Hart 0 stores x
  and takes `lr` of y, reserved by another hart first; hart 1 stores
  y, runs `fence w, r` and loads x. Each side takes its order from its
  own instruction, as isa.md 5.5 gives it: hart 1's from the fence,
  hart 0's from the `lr`. Hart 1 writes x before each try, so hart 0's
  store has to take the line back and waits longer. 200,000 tries,
  optimised build (`cargo test --release`), on this arm64 Mac, for the
  test's first version, without hart 1's fence (MEASURED; the fixed
  version's runs are under Granny's re-review, below):

  | code | tries ending both-0, per run |
  |---|---|
  | no barrier | 95,842; 164,756; 182,650 |
  | no barrier, with other work running | 66,551; 78,978; 60,499; 61,209; 61,491 |
  | barrier | 0 in each of 15 runs |

  A debug build never showed it (0 in 3 runs of 200,000 and one of
  3,000,000, without the barrier): it runs too many instructions
  between the store and the `lr` for the store still to be waiting. So
  the test is ignored in debug builds, `cargo test` included, and runs
  under `--release` and under Miri. Miri's emulated store buffers gave
  both-0 in 5 of 20 tries without the barrier, and none with it
  (MEASURED). x86-64's store buffer allows the same reordering
  (REASONED, not measured); on any host the test asserts that no try
  ends both-0, so it passes wherever the barrier is.
- **Granny's re-review.** The `lr` barrier is right and enough: she
  traced every path, and her mutant without it failed 5 of 5. The test
  as first written had hart 1 run `sw y; lw x` with nothing between,
  which isa.md 5.5 lets reorder; it leaned on `after_store`'s barrier
  after a store that clears an epoch. With that barrier removed (in
  `Signals::cleared`) and the `lr`'s kept, it failed 5 of 5 (379 to
  96,110 both-0 a run, MEASURED, hers), reporting an `lr` bug that was
  not there. The comment's reason was wrong too: a word store loads and
  then stores, so it can overwrite an epoch unseen and run no barrier.
  Hart 1 now runs `fence w, r`, which the ISA asks for. Of the
  fixed test, 200,000 tries a run, release build (MEASURED): with both
  barriers, 0 in 6 of 6 runs; with the `lr`'s barrier and not
  `cleared`'s, 0 in 6 of 6; with `cleared`'s and not the `lr`'s, it
  fails 6 of 6, at 129,090, 75,299, 33,896, 22,152, 34,167 and 58,358
  both-0. Granny's figures: without `cleared`'s barrier, passes 6 of 6;
  with both barriers out, fails 5 of 5 at 46,978 to 77,945. Without the `lr`'s barrier the
  fixed test still shows nothing in a debug build (0 in 3 runs of
  200,000, run with `--ignored`) and fails under Miri (both-0 in 3 of
  20 tries) (MEASURED).
- **`sc` and the AMOs** stay SeqCst host read-modify-writes. Rust's
  model does not promise that one keeps an earlier Relaxed store
  before it or a later load after it. x86-64's locked instructions do,
  and so do arm64's LSE ones (`casal` and the like, ARMv8.1 and later,
  every Apple silicon Mac), which Rust uses where it can (REASONED);
  Granny's litmus found none on the compare-and-swap path (MEASURED,
  hers, on an Apple silicon Mac). On ARMv8.0 Rust's outline atomics
  fall back to an `ldaxr`/`stlxr` pair, after which a later plain load
  may come before the store is seen: an AMO's or `sc`'s `aq` is not
  kept there. Linux adds `dmb ish` after `stlxr` for fully ordered
  atomics for that reason (REASONED; no such host here). platform.md
  says which of the three is what, that the `sc` and AMO part is the
  hardware's, and the ARMv8.0 gap. Eelco's call: parallel mode does
  not target arm64 without LSE for now, so the gap stays documented and
  no issue is filed (none of us runs such a host). Closing it would be a
  fence after each AMO and `sc`, behind a one-time LSE check, so Apple
  and x86 builds pay nothing.
- **Miri.** The crate's unit tests under Miri ended with "the main
  thread terminated without waiting for all remaining threads" on
  seeds 2 and 4 even without the new test, all tests passing: the `wrs`
  sleeper helper's thread was never joined and could still be ending
  when the last test (which uses it) returned. The helper now returns
  its thread, and each test joins it after the wake. All 9 unit tests
  pass under Miri on seeds 0 to 4 with no error (MEASURED).

**Rounds mode** (MEASURED). The release binary changes, but only in
parallel mode. Its hash is no evidence either way: cranelift's generated
`isle_*.rs` paths are embedded in it, so the same commit hashes
differently from another target directory (795a10c gave two hashes in
this PR's rounds). `objdump -d` of both, function by function with
addresses masked, finds 4,683 functions in each and 10 differing. Six
differ only in the alignment padding after them. The four with code
changes are all parallel mode's: `Port::load_reserved` (one `dmb ish`
added), and in register allocation and layout `Slot::unpark`,
`threads::run` and the thread closure of `run_with`.
`Hart::step::<Bus<PackedRam>>`, `Hart::step::<Bus>`,
`Machine<PackedRam>::round` and `Machine::round` are identical. The 33
example runs (11 programs, JIT, no JIT and `--ram packed`) give the same
output, step count and status on both binaries. With no rounds code
changed, the step counts and timings PR 4 measured stand.

**Acceptance: trylobite under `--threads`** (MEASURED). trylobite
b6bfebf, its image built with this worktree's release binary
(`DETRYTUS`), `notes.txt` added, and the session of trylobite's README
(`ls`, `cat notes.txt`, `fail`, `echo "one   arg" two`, `hello | upper
| wc`, `cat notes.txt | upper > shout`, `cat shout`, `ps`, `exit`)
given as `--input`, with `--no-jit --seed 1958 --clock 1767225600
--stats`, a fresh copy of the image each run. Rounds mode once per
hart count for reference (with `--max-steps`), then `--threads` three
times each, rotated. The host has 6 cores; its load average was 9 to
11 from other work throughout, so every run shared the host, and 6
harts plus the device and command threads oversubscribe it.

| harts | mode | prompt | to the prompt, s | whole run, s | exit |
|---|---|---|---|---|---|
| 1 | rounds | yes | 0.056 | 0.223 | 0 |
| 1 | threads | yes, 3 of 3 | 0.088, 0.171, 0.090 | 0.240, 0.651, 0.268 | 0 |
| 3 | rounds | yes | 0.090 | 0.349 | 0 |
| 3 | threads | yes, 3 of 3 | 0.084, 0.119, 0.090 | 0.301, 0.361, 0.303 | 0 |
| 6 | rounds | yes | 0.099 | 0.393 | 0 |
| 6 | threads | yes, 3 of 3 | 0.100, 0.088, 0.109 | 0.402, 0.339, 0.363 | 0 |

Rounds mode took 3,884,928, 3,452,759 and 3,487,840 steps; under
threads `--stats` gave, for instance, `instret -3:1330912 -2:708522
-1:745222 0:1179252 1:132865 2:100056` on 6 harts. The session is too
short for threads to pay: about 4 million instructions, a quarter of a
second, most of it one shell and its servers passing messages.

Every console was compared with rounds mode's for the same hart count
after masking what the schedule and the clock decide: where svcd's two
lines ("started dhcp", "started sshd") fall, which the shell's echo of
`cat notes.txt` can split mid-word in either mode; `ps`'s TIME column
(rounds there, microseconds here); and the count of timer interrupts at
the end (101 to 144 in rounds mode, 0 to 5 under threads, a 10 ms
slice against runs of a quarter of a second). With those masked, all 9
threads consoles equal rounds mode's, but for one more thing: on 3 and
6 harts, 5 runs of 6, the shutdown kills svcd (process 8) after its
children rather than before them, the same four kills in another order.
That is scheduling, not a bug (TRACED, trylobite b6bfebf
kernel/rust/trykern/src/thread.rs): `kill_one` only sets `PCB_KILLED`
(and readies a blocked process); "process N killed" is printed by
`rk_on_kill`, which kernel/trap.s reaches when the killed process next
enters the kernel or is resumed. With several harts that order is the
order the processes are next dispatched across harts.

**The ping-pong demo** (demo.s, examples/pong.s; survey 4.4). On 1 and
3 harts, 3 runs each under threads, every message is sent and received
and the run exits 0, but the timer never preempts pong: "0 timer
interrupts" where rounds mode has 4 and 6. pong spins `QUANTUM`
iterations "past a slice", a slice counted in rounds; interpreted at
host speed that is well under the 10 ms slice, so pong reaches its
`recv` first and its "got 1" comes after ping's "sending 3" (1 hart, 3
of 3 runs), or the lines interleave otherwise (3 harts). As the survey
expected; the demo, not the machine, assumes rounds (REASONED).
trylobite's harness (tests/kernel.py) passes `--max-steps` and parses
`N steps, exit`, so these boots were driven by a scratch script; that
is trylobite #285.

### 2026-12-14 · The tests run on arm64 too (#114, stage 4, PR A)

Stage 4 (litmus tests and arm64 CI) was approved as surveyed, all eight
recommendations:
- Litmus tests sit at the Port. Guest programs wait for the JIT
  (stage 5): the interpreter puts about 22 ns between two guest
  accesses, which hid every reordering (0 of 1,000,000 for guest SB and
  MP, with the harts overlapping in about 44% of tries) (MEASURED).
- Keep the weakest host fence per ISA fence, and document which
  guarantees rest on the hardware.
- A case is validated when a broken build fails it on at least one host
  where its allowed twin shows.
- arm64 Linux in CI now; macOS later.
- Miri in its own workflow.
- MMIO shapes are left out of the table.
- A test of the instruction-to-Port mapping.
- 200,000 to 1,000,000 tries a case, at most about 10 s a host.

PR A adds `ubuntu-24.04-arm` to CI as a matrix. That runner is free
and unlimited for a public repository (GitHub's docs). Rust's aarch64
Linux target uses outline atomics, which pick LSE at run time, while
the macOS target has LSE inline (MEASURED from the target specs). So
the runner tests a path no Mac does.

Both hosts run `cargo test` and the release tests of the parallel
crate. Format, lint and the wasm build run on x86-64 only, since they
do not depend on the host. The arm64 leg first checks
`/proc/cpuinfo` for `atomics`, because parallel mode does not target
arm64 without LSE. The runner is Neoverse N2 (Armv9), so it should
pass (REASONED).

### 2026-12-14 · Litmus tests at the Port (#114, stage 4, PR B)

The litmus table, the mapping test and the docs that go with them.
Labels: **MEASURED**, **TRACED**, **REASONED**. Every measurement is
on this Mac, an Apple A18 Pro (arm64, LSE), release builds. x86-64 and
Neoverse N2 (the CI runners) were not measured locally.

**The table** (rust/parallel/src/tests/litmus.rs). Each case has a
name, its harts' operations as data (a store, a load, `fence p, s`,
`lr`, `sc`, an AMO, `fence.i`, a fetch, a page walk's load, a
dependency, a block run), a reset per hart that also decides whose
cache holds each line as a try starts, the forbidden outcome, the rule
that forbids it, a Miri flag, and an allowed twin. One test,
`no_litmus_case_ends_in_its_forbidden_outcome`, runs every case and
asserts no forbidden outcome, printing each case's count and its
twin's. As data, the cases can later be assembled into guest programs
for the JIT (stage 5).

- **The `lr` test is a case now.**
  `an_lr_orders_the_harts_earlier_store_before_it` became
  "SB+lr.rl+fence w,r", with the same shape and reset, so stage 3's
  fix stays pinned.
- **Masking barriers are kept out** (survey section 2). Only the
  reservation cases put an epoch in a word, since a store that clears
  one runs a full barrier (`Signals::cleared`). Each run writes its
  words once before the tries, so the page's AcqRel install happens
  first.
- **Three meets a try**: start, end, and one after the leader reads
  the words, before any hart's next reset. The first version had two.
  Its leader read the words while another hart was already resetting
  them, which pulled lines back and hid the reordering. The `lr` case's
  twin then showed 1 in 200,000, against 29,164 and 52,242 with the
  third meet (MEASURED). It could also have given a false failure.
- **Twins keep their fences as `fence` with empty sets**, which order
  nothing, so they make the Port calls of a build whose barrier is
  missing. Without that call between the accesses, this core showed
  MP in 3,374 to 12,696 of 200,000, R in 5,777 to 34,266, and IRIW in
  4 and 15, over clean runs. With it, all three show 0 or nearly 0
  (MEASURED), and so did the mutants. A twin that leaves the call out
  overstates what a case can catch. Twins are printed, not asserted.
- **Debug builds** skip the table, as they skipped the `lr` test.
  `cargo test --release -p detrytus-parallel --lib` runs it, and CI now
  passes `--show-output` so the counts reach the log.
- **The time**: 3.37 to 3.58 s for the whole table, twins included,
  over 3 runs (MEASURED, load average 3 to 4), with IRIW at 500,000
  tries. IRIW now makes 200,000 like every other case (below).

**Giving up** (Granny's review). The first version gave a case's run
20 s in all, which failed a correct build on a busy host. With busy
loops beside the table, 4 loops failed 3 of 3 and 6 failed 1 of 1,
both in IRIW; 8 passed, IRIW taking 26.2 s (MEASURED by Granny). Here,
4 loops failed (exit 101, 27.1 s) and so did 6 (exit 101, 30.7 s)
(MEASURED). Now hart 0 counts the tries that ended, after each try's
third meet. `count` looks once a second and gives up only when that
count has not moved for 20 s. Giving up sets a flag that the meets and
the polling waits look at once every 4,096 turns, so a try makes no
access for it unless it waits that long. Each hart then leaves at its
next meet, the case fails by name, and the table goes on to the next.
A hart that panics gives its run up too.
- After the fix: unloaded 3.86 s; 4 loops passed in 240.6 s, 233.0 s
  of it IRIW; 6 loops passed in 555.4 s, 536.4 s of it IRIW. Every
  other case took under 9 s (MEASURED, one run each, Syncthing using
  about a core as well).
- IRIW is slow there because each of its tries needs all four harts on
  a core at once, three times, and the busy loops leave fewer free
  cores than harts. Yielding at every turn once a wait passed 4,096
  changed little (IRIW 230 s with 4 loops, 396 s with 6, 35 s with 8,
  one run each) and was dropped.

**Readers poll.** The MP-shaped readers spin until the flag is not 0,
so every try counts. A single-shot reader (`lw y; lw x`) almost never
saw y = 1: 9 to 13 of 300,000 to 1,000,000 tries. A delay before it
went from never to always within 10 spins, and showed the reordering
in at most 2 of 300,000 (MEASURED). Load-to-load reordering on this
core is that rare, so the reader-side cases are not validated here
(below).

| case | rule | Miri | twin, 3 runs of the final table |
|---|---|---|---|
| CoRR | 5.5 rule 1 | yes | none |
| CoRR, a word then a tryte of it | rule 1 | yes | none |
| CoWW | rule 1 | yes | none |
| CoRW | rule 1, LV | yes | none |
| CoWR | LV | yes | none |
| SB+fence w,r+fence w,r | rule 2 | yes | 12,394; 902; 13,609 |
| SB+lr.rl+fence w,r | rules 4, 2 | yes | 58,234; 21,944; 31,125 |
| SB+amoswap.aqrl+fence w,r | rule 4 | no | 28,479; 34,143; 47,804 |
| SB+amoadd.aqrl z between+fence w,r | rules 3, 4 | no | 53,043; 59,428; 30,679 |
| MP+fence w,w+fence r,r | rule 2, LV | yes | 0; 0; 0 |
| MP+amoswap.rl+amo.aq | rules 3, 4 | yes | 2,595; 2,145; 10,881 |
| MP+fence w,w+address dependency | rules 2, 7 | no | 0; 0; 0 |
| MP+sc.rl+fence r,r | rules 4, 2 | yes | 0; 0; 0 |
| MP+fence w,w+lr.aq | rules 2, 3 | yes | 0; 0; 0 |
| MP+fence w,w+page walk | emulator: walk_load Acquire | yes | 0; 0; 0 |
| MP+fence w,w+fence.i | 7.12, rule 2 | yes | 0; 0; 0 |
| LB+fence r,w+fence r,w | rule 2 | no | 0; 0; 0 |
| LB+data dependencies | rule 7 | no | 0; 0; 0 |
| LB+control dependencies | rule 7 | no | 0; 0; 0 |
| IRIW+fence r,r+fence r,r | rule 2, LV | no | 0; 0; 0 (at 500,000) |
| WRC+fence r,w+fence r,r | rule 2, LV | yes | 0; 0; 0 |
| 2+2W+fence w,w+fence w,w | rule 2 | no | 0; 0; 0 |
| S+fence w,w+fence r,w | rule 2 | no | 0; 0; 0 |
| R+fence w,w+fence w,r | rule 2 | no | 0; 9; 0 |
| lr/sc increments | atomicity, 7.9 | yes | 196,693 to 199,421 |
| amoadd increments | atomicity, 7.9 | yes | 197,512 to 199,548 |
| tfill beside an st | atomicity, 7.14 | yes | 155,578 to 164,587 |

Two rows need a word (Granny's review):
- **The page walk case pins the emulator, not the ISA** (until ISA
  0.19, which promises it: see the entry "ISA 0.19" below). isa.md 5.5
  makes walks separate observers, sure to see earlier stores only
  after `fence.vm`, and rule 7 does not cover them. The case pins that
  `PackedRam::walk_load` is Acquire, so a walk that finds an entry
  sees the table it points to (TRACED).
- **WRC natively checks less than its name.** The middle hart's store
  waits on its poll of x, a control dependency the hardware keeps, so
  its `fence r, w` is not needed there. Natively the case checks the
  reader's `fence r, r` and multi-copy atomicity; under Miri, which
  has no dependencies, it checks both fences (REASONED).

Miri is "no" where only the hardware forbids the outcome (platform.md
Fences): IRIW, 2+2W, S, R and LB need a multi-copy atomic host and
Release fences that order for every core (REASONED); the dependency
cases need the host to keep dependencies; and an AMO keeps an earlier
store before a later load only on the hardware (stage 3). Under Miri the
table skips those cases and makes 20 tries of the rest. It passed
there, nightly 2026-12-11, 489 s: every case 0 forbidden, and every
twin showed, 4 to 19 of 20, the MP-shaped ones included, which never
showed on this core (MEASURED). Miri spends about 16 s setting up each
run. That run was compiled before two comment edits and a lint fix
(`is_multiple_of` for `%`), which change nothing it ran.

**Mutants** (MEASURED). Each was made in a scratch copy outside the
worktree and checked against the full table, 200,000 tries a case,
counts of forbidden outcomes per run. A first matrix was thrown away:
copying the worktree back kept old mtimes, so cargo kept the previous
mutant's build. The script now copies by content, and every run
reported here was preceded by a clean build that passed.

| mutant | cases it failed, per run |
|---|---|
| P1 `fence` SeqCst arm removed | SB+fences 3 of 3 (4,538; 4,973; 10,418); SB+amoadd between 2 of 3 (1; 199); SB+amoswap 1 of 3 (1); R 1 of 3 (1) |
| P2 Release arm removed | none, 3 runs |
| P3 Acquire arm removed | none, 3 runs |
| P4 the `lr` barrier removed | SB+lr 3 of 3 (37,175; 39,657; 37,004) |
| P5 `fence_i`'s Acquire removed | none, 3 runs |
| K1 AMO compare-and-swap Relaxed | SB+amoadd between 3 of 3 (2,819; 1,618; 2,167); MP+amos 3 of 3 (575; 904; 329) |
| K2 `sc` compare-and-swap Relaxed | none, 3 runs |
| K3 the walk's load Relaxed | none, 3 runs |
| K4 `lr`'s load and compare-and-swap Relaxed | none, 3 runs |
| A1 AMO a load then a store | SB+amoswap 2 of 2 (9,081; 20,578); MP+amos hangs, 2 of 2 |
| A1, MP+amos's reader polling with loads | SB+amoswap (9,756; 17,643); amoadd increments 2 of 2 (194,705; 199,153) |
| A2 `sc` a load, compare, store | lr/sc increments 2 of 2 (110,353; 95,885) |
| A3 a tryte store a load then a store | tfill beside an st 2 of 2 (20,736; 12,564) |
| A4 a partial-word run a load then a store | tfill beside an st 2 of 2 (105,235; 29,726) |
| D1 Release and Acquire arms removed | none, 3 runs |
| D2 Release arm and `fence_i`'s Acquire removed | MP+fences 1 of 3 (1) |
| D3 Release arm removed, walk Relaxed | MP+page walk 1 of 3 (1) |
| D4 Release arm removed, `lr` Relaxed | none, 3 runs |
| D5 `sc` Relaxed and the Acquire arm removed | MP+sc.rl 3 of 3 (252; 609; 15) |

Under A1, MP+amos's reader polls with an AMO that writes back what it
read. A non-atomic one can write 0 over the writer's flag, and the
reader then spins until the 20 s bound: a lost update, shown as a
hang. The table stopped there, so a second run had that reader poll
with loads, to reach the increment case. Since the giving-up fix
(above) it goes on: under A1 the table reports "MP+amoswap.rl+amo.aq:
no try ended for 20 s, after 0 of 200000", and amoadd increments then
fails, 115,700 of 200,000 (MEASURED, one run).

**Mutants under Miri** (MEASURED, nightly 2026-12-11, 20 tries a
case, twins skipped, one run each, about 286 s a run). The six that no
case caught on this core:

| mutant | cases it failed under Miri, forbidden of 20 |
|---|---|
| P2 Release arm removed | MP+fences 8; MP+lr.aq 6; MP+page walk 7; MP+fence.i 11; WRC 11 |
| P3 Acquire arm removed | MP+fences 9; MP+sc.rl 11; WRC 11 |
| P5 `fence_i`'s Acquire removed | MP+fence.i 11 |
| K2 `sc` compare-and-swap Relaxed | MP+sc.rl 9 |
| K3 the walk's load Relaxed | MP+page walk 9 |
| K4 `lr`'s load and compare-and-swap Relaxed | MP+lr.aq 4 |
| none | none, the run passed |

So Miri catches every single-barrier mutant this core cannot show, in
the cases Rust's model judges. That is the case for PR E's workflow:
it is the only check here that sees a missing Release or Acquire
barrier, `fence.i`'s, the walk's or the acquire side of `lr`.

**Validated on this host** (decision 3: a broken build fails the case,
and its twin shows here):
- SB+fences (P1), SB+lr (P4), SB+amoswap (A1), SB+amoadd between (K1),
  MP+amos (K1; A1 hung it, which is no forbidden outcome), lr/sc
  increments (A2), amoadd increments (A1), tfill beside an st (A3, A4).
- Weakly: R (P1, one try in one run of three, and its twin showed 9 in
  one run of three).

**Validated under Miri (Rust's model)**, for `miri: true` cases only,
from the Miri mutant table: MP+fences (P2, P3), MP+sc.rl (P3, K2),
MP+lr.aq (P2, K4), MP+page walk (P2, K3), MP+fence.i (P2, P5) and WRC
(P2, P3). Every twin of these showed under Miri. This holds only once
PR E runs Miri in CI; until then nothing runs it.

**Not validated on this host:**
- MP+sc.rl, except against a double mutant (D5, 3 of 3). Its twin
  keeps the reader's fence, so it shows only in that broken build.
- MP+fences, MP+address dependency, MP+lr.aq, MP+page walk,
  MP+fence.i, the three LB cases, IRIW, WRC, 2+2W and S. Their twins
  never showed (D2 and D3 got 1 try each in one run of three, which is
  not enough to count).
- The five coherence cases have no Port ordering to weaken: a word is
  one host atomic, and Rust's per-location coherence holds it. No
  mutant can validate them. They are regression guards, for a change
  that could break coherence: a new word layout, or the JIT caching
  pages (#173).
- No case caught P2, P3, P5, K2, K3 or K4 on its own here. So a
  Release or Acquire barrier, `fence.i`'s, the walk's, or the acquire
  side of `lr` could go missing on this host without a failure. Miri
  catches each (above), in MP+fences, MP+sc.rl, MP+lr.aq, MP+page
  walk, MP+fence.i and WRC.
- Validated nowhere yet: MP+address dependency, the three LB cases,
  IRIW, 2+2W and S. Only hardware forbids them, so Miri cannot judge
  them, and no twin of theirs has shown on this core.
- On x86-64, `fence(Release)` and `fence(Acquire)` compile to nothing
  and TSO orders all but a store before a later load. So of the
  ordering twins only the SB-shaped and R ones can show there. The
  atomicity twins (lr/sc and amoadd increments, tfill beside an st)
  lose updates on any multi-core host, and will show there too
  (REASONED, not measured).

**Reading the CI logs.** The "Test parallel, release" step prints,
under the test's stdout, one line a case: name, rule, `miri`, tries,
`forbidden N` (must be 0) and `twin M`, how often the allowed outcome
showed on that runner. A case with M above 0 on a runner can catch its
broken ordering there. The first CI run of this PR gives the
ubuntu-latest (x86-64) and ubuntu-24.04-arm (Neoverse N2, outline
atomics) figures to add here. If N2 shows the reader-side or LB twins
where this core does not, that runner validates them. If it does not,
a macOS runner (an M1) is the next candidate, as the survey suggested.
Granny's review tried a branchless reader, sampling instead of
polling: it too saw 0 reader-side reorderings on this core (MEASURED
by Granny), so polling is not what hides them here. If N2's
reader-side twins stay at 0 in CI, try such a reader there before
concluding that N2 cannot show them either.

**The mapping test** (rust/parallel/src/tests/mapping.rs). A recording
`Memory` around a Port notes every call that reaches or orders memory
(fetches, queries, code marks and `time` are not noted). The test
steps a real `Hart` through one instruction at a time and compares the
calls:
- `fence` with nine pred/succ pairs, the I/O sets included;
- `fence.i`; `fence.vm` with and without operands;
- `lr` and `sc` with each of none, `.aq`, `.rl`, `.aqrl`;
- every AMO and `cas` with each of those;
- `wrs` after an `lr`, which must wait and make no call at all.

The Port is not told `aq` or `rl`, so the test pins that each of these
is exactly one call, whatever its ordering. Mutants in hart.rs, each
failing the test named for it (MEASURED):
- pred and succ swapped (`fence w, r`);
- pred cut to two sets (`fence`);
- `fence.vm` without its fence;
- `fence.i` not asking the Port;
- `lr` as a plain load (the `lr` test, and the `wrs` test, whose hart
  no longer waits);
- `sc` as a plain store;
- an AMO as a load then a store;
- a fence added to `wrs`. This pins the design, not the ISA: isa.md
  7.9 says `wrs` reads and writes no memory, and forbids no barrier.

**Docs.** platform.md Fences now names the guarantees that rest on the
hardware beyond AMOs and `sc`: IRIW with `fence r, r`, 2+2W, S, R and LB
with Release fences, and every dependency. Rust could give the fence
shapes with a full barrier per `fence`, and the dependencies only with
an Acquire load per guest load, no fence. It also says what Miri can
judge, and that device accesses are over-ordered under one lock, so a
missing driver fence cannot show under `--threads` (trylobite #279).
That is also why the table has no device shapes.

**Rounds mode.** Only test code (`#[cfg(test)] mod tests`, lib.rs),
CI and docs changed, so no build of the machine changes and there is
no disassembly to compare (TRACED).

**IRIW's tries and a CI backstop** (Granny's re-review). IRIW went
from 500,000 tries to 200,000, which cuts its worst case 2.5 times
under load (4 to 9 minutes in the busy runs above). The extra tries
bought nothing: its twin was 0 at 500,000 here, x86 TSO cannot show
IRIW, Miri cannot judge it, and no load-to-load reordering showed
through the Port on this core even with a sampling reader (MEASURED,
review). It stays a guard, validated nowhere. If N2's twin ever shows,
raise its tries for that runner. CI's release step also gets
`timeout-minutes: 15` as a backstop for a stuck run. Running the table
alone (`--test-threads=1`) would buy nothing, because the other 13
tests finish in 0.00 s, long before IRIW (MEASURED, review). Parking
the harts in the meets was left out: futex wakes would start each try
less closely together and could blunt the SB cases, which are the ones
that catch mutants (REASONED).

### 2026-12-14 · The litmus table on CI's hosts; Miri in CI (#114, stage 4, PR E)

**What the runners showed.** These are the first CI figures for the
litmus table: #185's run 49367705972 at e267c24, release, 200,000
tries per case (MEASURED). Every case gave `forbidden 0` on both
runners.

The twin counts were:

| case | ubuntu-latest (x86-64) | ubuntu-24.04-arm (Neoverse N2) |
|---|---|---|
| SB+fence w,r+fence w,r | 0 | 14 |
| SB+lr.rl+fence w,r | 0 | 577 |
| SB+amoswap.aqrl+fence w,r | 0 | 2 |
| SB+amoadd.aqrl z between+fence w,r | 0 | 79 |
| MP+sc.rl+fence r,r | 0 | 1 |
| R+fence w,w+fence w,r | 0 | 1 |
| lr/sc increments | 140,421 | 103,901 |
| amoadd increments | 159,045 | 105,293 |
| tfill beside an st | 51,925 | 86,097 |
| every other case with a twin | 0 | 0 |

The release step's tests took 8.85 s on x86-64 and 7.59 s on arm64.

What the runners showed:
- **On N2**, the SB-shaped twins show, though far less often than on
  this core (2 to 577, against thousands here). So the store-to-load
  shapes reorder on N2, and it can catch a missing store-to-load
  barrier, the `lr` one from #183 included.
  - For the fence cases the twin is exactly the build whose barrier
    is missing (an empty-set `fence`), so a twin above 0 says,
    directionally, that such a build can fail there.
  - Each figure is one sample. A twin count does not predict a mutant's:
    on this core, with `fence(SeqCst)` gone from `Port::fence`,
    SB+fence's forbidden count over five runs was 30, 702, 5, 25 and 19,
    against twins of 80 to 912; with the `lr` barrier gone, 22,488
    against a twin of 31,486 (MEASURED by Granny). So a mutant may show
    0 in a run where its twin showed a few (REASONED; none of her runs
    did). MP+sc.rl and R showed once each and SB+amoswap twice: too few
    to call them validated on N2. That the `lr` mutant fails on N2 rests
    on its twin; a mutant run on that runner would settle it.
  - The reader-side, LB, IRIW, 2+2W, S and WRC twins stayed at 0, as
    they do here.
- **On x86-64 every ordering twin was 0, the SB ones included**, though
  TSO allows SB. Why is not known. It may be the runner's scheduling (4
  vCPUs, by GitHub's docs), or the Port's per-access work between the
  store and the load; neither is measured. So on x86 the table catches
  only the atomicity mutants. The earlier sentence that the SB twins
  "can show there" was too hopeful.
- **The sampled reader for N2** that Granny suggested stays a
  possible next step. Nothing here needs it yet.

(The runner models, Neoverse N2 and the x86 VM, come from GitHub's
runner docs, not the logs: REASONED.)

**Miri in CI.** A new workflow, .github/workflows/miri.yml, runs Miri
on ubuntu-latest:
- on a weekly schedule, on manual dispatch, and on pull requests that
  touch packed.rs, memory.rs (the epochs behind `after_store`),
  ram.rs, the two Miri test files, the parallel crate or the workflow
  itself. hart.rs is left out: under Miri no test takes an instruction
  to the Port (the mapping tests are left out, below), so a change
  there gives Miri nothing new;
- pull requests use a pinned nightly, nightly-2026-12-13 (rustc
  1.102.0-nightly fb83c26bd 2026-12-12, the one the local runs used; its
  manifest has Miri for x86_64 Linux, MEASURED), so one goes red only
  for its own change; the weekly run takes the latest nightly, which
  shows when a bump is due. A new push to a pull request cancels the run
  before it;
- (each step runs `cargo +$NIGHTLY miri test`, written below as
  `+nightly`)
- `cargo +nightly miri test -p detrytus-parallel --lib --
  --show-output`, which is the litmus table's Miri-OK cases at 20 tries
  each, plus the crate's unit tests;
- `cargo +nightly miri test -p detrytus-core --test packed_threads`,
  which ran here in 78 s with 8 passed (MEASURED);
- `cargo +nightly miri test -p detrytus-core --test tryte_ram_copy`,
  TryteRam's block copy, whose aliasing only Miri sees (#172): 3
  passed in 15 s here (MEASURED).

Miri's seed is fixed, so a rerun on the same code and nightly explores
the same interleavings. It still has the power: on the litmus table,
Miri caught each of three mutants Granny made, `walk_load` Relaxed
(10 of 20), `Port::fence`'s Release and Acquire arms gone (6 cases, 6
to 12 of 20), and `fence_i`'s Acquire gone (13 of 20) (MEASURED by
Granny). More seeds (`-Zmiri-many-seeds`) would multiply the time; left
out.

It is a workflow of its own so that CI's per-PR time does not grow;
the parallel crate alone took 493 s under Miri here (PR B). With it,
the "validated under Miri" line in PR B's entry holds on CI and not
only locally: MP+fences, MP+sc.rl, MP+lr.aq, MP+page walk,
MP+fence.i and WRC. Miri is the only check that a Release or Acquire
in the Port is still there, on every host we run.

**The mapping tests are left out under Miri.** The first run of this
workflow's command, made here, stopped at the mapping tests from PR B:
the assembler calls `current_dir`, which Miri's isolation refuses
(MEASURED). Those tests step one hart on one thread, so Miri has
nothing to judge in them. `mod mapping` is `#[cfg(not(miri))]`, and
every other build still runs them. With that change the parallel crate
passes under Miri here: 9 tests in 480 s, `forbidden 0` throughout,
and every Miri-OK case's twin showing in 5 to 20 of 20 tries
(MEASURED). The counts move with how the other tests interleave:
Granny's run of the table alone had SB+lr.rl's twin at 3 of 20.

### 2026-12-14 · The JIT's kept pointers stay valid (#173; #114, stage 5, PR 1)

The JIT keeps three kinds of raw pointer across calls back into Rust,
and each was made in a way that a later Rust borrow or move
invalidates under Rust's aliasing rules (TRACED, then MEASURED under
Miri):
- **Page pointers.** `remember` (jit/src/lib.rs) stores the pointer
  `Hart::jit_page` returns, made in `TryteRam::page_ptr` from
  `page_mut`'s `&mut [i16]` into the page's `Box<[i16]>`, in the
  JIT's page table, and compiled code loads and stores through it for
  as long as the hart's view holds, across calls and across the
  interpreter's steps between them.
- **The registers pointer.** `run` made `Ctx.regs` from
  `(*hart_ptr).regs_mut()`, a pointer under a `&mut Hart`, and every
  helper then made `&mut *ctx.hart` while compiled code went on using
  `regs`.
- **The tlut table pointer.** `compile` embeds each `tlut`'s spread
  table, `TlutGroups::groups()`, as a constant in the code, then moves
  the `TlutGroups`, a `Box<[u8; 729]>`, into the block's table list
  (jit lib.rs:665 to :667, from 0433b74). The move retags the Box as
  unique, and `helper_tlut`'s `&*groups` is then invalid under Stacked
  Borrows (Tree Borrows allows it). The first audit missed this one;
  Granny's review found it (MEASURED by her and here).

The practical risk was low: the accesses through these pointers are in
Cranelift's output, which LLVM never sees (REASONED, as in the issue).
But it was undefined behaviour in Rust's model, of the class #172
fixed in the block copy, and stage 5 reshapes exactly this pointer API
(`ram_page`/`jit_page` become per-layout methods in PR 2), so it is
fixed first, at the storage, not guarded.

**The audit** (TRACED at 96a5256; every borrow of a page that can
happen while compiled code holds a pointer into it, which, since the
page table outlives each call, is any Rust access between two compiled
ones):

| where | borrow | reached from |
|---|---|---|
| ram.rs:209, `page_ptr` | `page_mut`'s `&mut [i16]` | `Bus::ram_page` <- `Hart::jit_page` <- `remember` (a second slot for the same page: the store slot after the load slot); `copy_trytes`, `fill_trytes`, `read_trytes` <- the bus's block runs <- `Hart::jit_memory` (`helper_memory`: `tmove`, `tfill`, `bsum`, `wsum`) and the interpreter |
| ram.rs:405, `fill_trytes` | `from_raw_parts_mut` over the run | as above, `tfill` |
| ram.rs:326, `store` (word) | `page_mut` | `Bus::write` <- `sw`, `swm`, AMOs, `sc`, `helper_store`'s slow path |
| ram.rs:433, `poke` | `page_mut` | tryte stores (`st`, binary and network stores), a word store across a page edge, `dma_in` (a received frame, bus.rs:398), `Bus::poke` (loaders: cli main.rs:510, threads.rs:36, debug engine.rs:156, wasm lib.rs:76) |
| ram.rs:438, `dma_page_in` | `page_mut` | a block read (bus.rs:448) |
| ram.rs:292, :302, :450, :215 (`get`, `word`, `dma_page_out`, `trytes`) | shared, through the box | every load, a block write, the debugger; under Tree Borrows a foreign read would freeze the kept pointer's `&mut` parent, so a later compiled store would be forbidden (REASONED: Granny's Tree Borrows probe of it did not fail) |
| jit lib.rs:1203, `Ctx.regs` | `regs_mut`'s `&mut self` | invalidated by `&mut *ctx.hart` in `helper_load` (:314), `helper_store` (:337), `helper_system` (:373), `helper_memory` (:391), `helper_compute` (:409) |
| jit lib.rs:665 to :667, `Kind::Tlut` | the `Box<[u8; 729]>` moved into `tables`, retagged unique | `helper_tlut`'s `&*groups` (:362), every compiled `tlut`; Stacked Borrows only |

Not affected: `Ctx.load_pages`/`store_pages` (made from the JIT's own
`Views` each call; nothing reborrows them during it), `Ctx.insns`
(shared), `Ctx` itself (helpers reborrow it from the pointer compiled
code was called with), and `PackedRam` (atomics behind `&self`).

**The fix.**
- **Pages:** a `TryteRam` page is a `Page`, a `NonNull<i16>` to its
  `PAGE` trytes, allocated once (a leaked `Box<[i16]>`) and freed on
  drop. Rust reads and writes through that pointer by offset, as
  compiled code does, so every pointer into a page carries the
  allocation's own provenance, and no access invalidates another.
  Nothing makes a `&mut` into a page; shared slices are made only for
  reads that end within a call (`trytes`, `dma_page_out`,
  `read_trytes`). `tfill` writes a tryte at a time through the pointer
  instead of through a `&mut` slice. `Page::get` and `set` keep the
  index check the slices had. `TryteRam` stays `Send` and `Sync`,
  asserted at compile time.
- **Registers:** `Hart::regs_ptr(hart: *mut Hart)` names the field
  through the raw pointer (`&raw mut (*hart).regs`), so the pointer
  carries `hart_ptr`'s own provenance, which a helper's
  `&mut *hart_ptr` leaves valid. It replaces `regs_mut`, whose only
  user this was. `Ctx::new` makes every pointer in a call's context,
  for `run` and for the JIT's own test, so the derivation has one
  source.
- **tlut tables:** `TlutGroups` holds a `NonNull` to its table, a leaked
  `Box` freed on drop, as `Page` does: a move copies the pointer and
  retags nothing, so a pointer from `groups()` stays valid wherever the
  `TlutGroups` moves. That is `groups()`' contract now. The table is
  never written after `new`. `apply_groups` and `helper_tlut` are
  unchanged.

**Why a raw allocation, not `Cell` or `UnsafeCell` elements.** Each
would make Rust's own accesses safe code, but the page would still be
a `Box`, and a `Box` is retagged as unique when it moves through a
function argument, under both models: the kept pointers would rest on
the map never passing its boxes by value, which nothing enforces
(REASONED). A pointer from a raw allocation has no such parent. The
speed is the same either way (REASONED: `Cell<i16>` and a raw `i16`
access compile to the same load or store); the raw allocation keeps
the rule in one small type whose every method is one pointer access.

**Shape for PR 2.** `page_ptr`'s promise is now the layout's: a
pointer valid as long as the RAM, which no access the RAM makes
invalidates. `ram_page`/`jit_page` can become per-layout methods
carrying that promise; `PackedRam` already keeps it (atomics behind
`&self`). Nothing else here is layout-specific.

One hazard for PR 2 to close in the API (REASONED by Granny, not
reproduced; not reachable today): `Accelerator::run` is safe, and `MemoryView` does not
name the bus. A `Jit` given to a new `Machine` whose view compares
equal would load and store through slots pointing into the old
machine's freed pages. Nothing reuses a `Jit` so today; PR 2 should
bind the view to the bus, or make reuse impossible.

**Tests.** tests/jit_pointers.rs models compiled code without the JIT:
it keeps `jit_page`'s pointer and then stores through the bus (words
and trytes), pokes, takes a second `jit_page` for the same page, runs
`tfill` and `tmove`, receives a frame and does a block read, reading
and writing through the kept pointer around each; and it keeps
`regs_ptr`'s pointer across `jit_compute` through `&mut *hart_ptr`, as
`helper_compute` does. Natively all 7 pass before and after. Under
Miri, each test run alone failed before the fix, with Stacked Borrows
and with Tree Borrows (14 of 14, MEASURED; the page pointer made at
ram.rs:211 and invalidated by `page_mut`, the registers pointer by the
helper's `&mut *hart_ptr`), and all pass after, with both, as does
tests/tryte_ram_copy.rs (MEASURED). A `regs_ptr` that goes through an
autoref `&mut` fails the registers test under both (MEASURED, a
mutant). The same file has Granny's tlut test: on 1e3d868 it failed
under Stacked Borrows at `&*at` (the Unique retag at the push) and
passed under Tree Borrows; after the fix it passes under both
(MEASURED).

jit lib.rs's `pointers_under_miri` (Granny's test) drives the real
helpers through `Ctx::new` with a stand-in for compiled code: stores
and loads through the page slot `remember` fills, through `regs`
across `helper_compute`, and a tlut table's pointer taken as `compile`
takes it, moved into a `Block`, read through `helper_tlut`. Under Miri
with both models (MEASURED):
- both tests pass, about 4 s each, the module alone;
- on 96a5256, with its `Ctx` literal, the helpers test fails under
  both at `*p.add(2)`, after the second `remember` (the page pointer
  invalidated at ram.rs:281), and the tlut test under Stacked Borrows
  at `&*groups` in `helper_tlut`;
- with `regs: Hart::regs_ptr(&mut *hart)` in `Ctx::new` (a mutant),
  the helpers test fails under both.

**Two Miri workflows.** Per Granny, the quick pointer checks run on
every pull request that touches what they cover, hart.rs and the JIT
included, without paying for the slow ones. miri.yml keeps the
parallel crate and packed_threads, with its path filter less the two
test files that left it. miri-fast.yml runs tryte_ram_copy,
jit_pointers and the JIT's `pointers_under_miri`, on pull requests
touching ram.rs, hart.rs, bus.rs, alu.rs, rust/jit/src, those tests
or itself, weekly and on demand, with the same pinned nightly. Two
files, not one with a paths-filter action: no third-party action, and
each keeps its own schedule and concurrency. The JIT crate's other
unit tests take minutes under Miri (the whole lib: 409 s with Stacked
Borrows, MEASURED), so only the module runs. Locally, each step from
a cold target directory, wall time: tryte_ram_copy 6 s, jit_pointers
11 s, the JIT module 17 s, its Cranelift build included (MEASURED;
a second, loaded run took 15 s, 29 s and 4 s for the tests alone).
miri.yml's two steps: the parallel crate 400 s, packed_threads 75 s
(MEASURED, the same way).

**No behaviour change.** Every gate passes: fmt, clippy
`--workspace --all-targets -D warnings`, `cargo test --workspace` (927
tests at 6cba075), `cargo test --release -p detrytus-parallel --lib`,
the WebAssembly build with rustup's stable toolchain, every step of
both Miri workflows, and actionlint on both (MEASURED). The eleven
example cases, each with the JIT, `--no-jit` and `--ram packed
--no-jit`, print the same output, step count and exit status as
96a5256 (33 runs, `diff` of the transcripts; MEASURED at 66ce565,
3cd28ac and 6cba075). trylobite 9a1d1df
(the commit the earlier stages measured on; a scratch worktree), its
image and generated code built by each binary: boot (`run --disk
--stats --clock 1767225600 --seed 1958`, stdin /dev/null) 783,875
steps and `make benchmark`'s run 162,241,403, JIT and `--no-jit`, the
same console and `wc`, and trykern.s, fsd-rust.s and ipd-rust.s
byte-identical between 96a5256, 66ce565, 3cd28ac and 6cba075
(MEASURED). trylobite's main, 69b4a4e, gives 800,965 and 152,903,079,
and the same console, on 96a5256, 66ce565 and 6cba075 (MEASURED). The
timing runs below check every run's steps and output too.

**Speed.** MEASURED on an Apple A18 Pro, trylobite 9a1d1df's image:
interleaved pairs, order alternating, only the detrytus process
timed, under `/usr/bin/time -l`, against a 96a5256 release build;
"control" is that build against a copy of itself, run beside each
set. Per-pair ratio medians over the pairs counted, the first pair
left out (in brackets, how many pairs ran higher than the base):

| workload | build | pairs | wall | instructions | cycles |
|---|---|---|---|---|---|
| benchmark, JIT | 3cd28ac | 14 | 0.9931 | 0.9953 (0/14) | 0.9947 |
| the same | control | 14 | 1.0120 | 1.0000 | 1.0030 |
| benchmark, `--no-jit` | 3cd28ac | 20 | 0.9978 | 0.9952 (0/20) | 1.0017 |
| the same | control | 20 | 1.0005 | 1.0000 | 1.0011 |
| boot, JIT | 3cd28ac | 60 | 1.0062 | 0.9966 (0/60) | 1.0005 |
| the same | control | 60 | 1.0063 | 1.0000 | 0.9999 |
| benchmark, JIT | 6cba075 | 14 | 0.9927 | 0.9952 (0/14) | 0.9935 |
| benchmark, `--no-jit` | 6cba075 | 14 | 0.9997 | 0.9952 (0/14) | 1.0061 |

So rounds got no slower: about 0.5% fewer instructions on the
benchmark both ways and 0.3% on boot, with wall time and cycles within
what the control moves (its wall IQRs were 2% to 5%; the load average
was 2 to 4, with a file sync running). The review's commits, TlutGroups
among them, left the instruction counts where 3cd28ac had them
(6cba075: IQR 0.0002 with the JIT, 0.0003 without; its `--no-jit`
wall IQR was 0.058).

**The index check's message.** At 66ce565, `Page::get` and `set`
checked with `assert!(i < PAGE, "tryte {i} of a page")`, and the
interpreter ran 0.19% more instructions than 96a5256 (`--no-jit`,
14/14 pairs; JIT 1.0005, boot 1.0025; wall and cycles within the
control). Single-change variants, medians of 3 runs of `--no-jit`
(MEASURED): `tfill` back to a slice fill, 1.00196, no change; no
check, 0.99250; the check without a message, 0.99542. So the message
was the cost. Granny TRACED why with `nm`: with the formatted message,
`<TryteRam as Ram>::get` was no longer inlined at 66ce565, so every
tryte load became a call. 3cd28ac keeps the check, without a message:
an index past the page panics, as the slice's did.

### 2026-12-15 · The JIT generic over memory (#114, stage 5, PR 2)

The JIT compiles for any memory that says how compiled code reaches
its pages, so the packed layout (PR 3) and the hart threads' `Port`
(PR 4) can get it without a second backend. This PR adds no layout:
only `Bus<TryteRam>` has a lowering, and rounds' compiled code is the
same, instruction for instruction (MEASURED, the snapshot below).
Option A of the stage 5 survey, as decided.

**As built.**
- `Accelerator<M: Memory = Bus<TryteRam>>`: `run` takes `&mut M`.
  `Machine<R>` holds a `Box<dyn Accelerator<Bus<R>>>`.
- `accel::JitMemory: Memory`, the core side, an `unsafe` trait (below):
  `type Layout`, the RAM type whose lowering compiled code uses;
  `ram_page`, a page's host pointer (the #173 promise: valid as long as
  the RAM, which no access invalidates); `ram_view`, the layout's part
  of the view (`RamView`: code pages, others' reservations); and
  `ram_id`, below. Only `Bus<TryteRam>` implements it; `Bus::ram_page`,
  `reserved_by_others` and `code_pages` moved into that impl.
  `Hart::jit_view` and `jit_page` are generic over it.
- The JIT crate: `Jit<M = Bus>`, `Ctx<M>` with `bus: *mut M` and one
  constructor, `Block<M>`; the helpers are `helper_*::<M>`, registered
  per `M` in `new_module` (`helper_tlut` touches no memory and stays
  as it was). `Gen` keeps arithmetic and control flow. Loads and
  stores go through `lower::Lower`, implemented per layout:
  lower/tryte.rs holds TryteRam's six arms (`bld`/`blds`, `bst`,
  `bldn`/`bldnh`, `bstn`/`bstnh`, `lt`/`lw`, `st`/`sw`) and
  `find_page`, moved verbatim (`self.` became `g.`). `compile` and the
  `Accelerator` impl carry `M::Layout: Lower`; `Lower` stays
  crate-private, so the bound is on those two, not on the public impl
  (a public bound on a private trait is the `private_bounds` lint).
- The `compile_fail` doc pair now says a JIT exists only for memories
  with a lowering. Stable rustdoc does not check a `compile_fail`'s
  error code, and the old example stands for any `R`, so a second one
  names `Machine<PackedRam>`: with `TryteRam` in its place it compiles,
  and the compiler's error is `Bus<PackedRam>: JitMemory` not satisfied
  (E0277; MEASURED, through a scratch example).

Differences from the survey: `JitMemory` names its layout
(`type Layout`) so the lowering is chosen at compile time by the RAM
type, and has `ram_id`, which the survey did not have (the hazard
below). It is an `unsafe` trait. It has no `cleared` hook yet: nothing
would call it, as a lowering is given only the load and store helpers,
so the PR that adds its first caller adds it with its route (widening
`Lower::access` or `Gen`, both crate-private). Compiling a hot block
moved out of `run` (the speed section).

**The reuse hazard** (#173's review, REASONED there, not reachable
then): `run` is safe and `MemoryView` did not name the memory, so a
`Jit` given to a second machine whose view compared equal would load
and store through page slots pointing into the first machine's freed
pages, and run blocks compiled from the first machine's code.
Reproduced (MEASURED): tests/reuse.rs runs a `Jit` on one bus and then
the same `Jit` on a second, both alive, with other data or other code;
on 1d3e3c5 and 5c62626 both tests fail (the second bus's word read 0,
wanted 222; the first bus's code ran). The JIT's own
`page_slots_from_a_dropped_bus_are_not_used`, through the real helpers,
drops the first bus before the second is used: it is undefined
behaviour under Miri ("alloc has been freed, so this pointer is
dangling") on both, while it reads 0 natively.

The fix, at the type: each `TryteRam` has a `RamId`, from a global
counter, never reused, and `MemoryView` carries the bus's. Page slots
are kept per view, so another memory's view never finds them, whatever
else compares equal. Compiled blocks are kept per (pc, physical page)
and were compiled from a memory's code, so `run` drops them, and takes
the new bus's code-write count, when the RAM id differs from the last
call's: a compare per call, a flush once per change. An id, not the
bus's address: an address can be reused after a drop (ABA); an id
cannot. Rejected: `unsafe fn run` (moves the rule to every caller), a
`Jit` bound by lifetime to its bus (`Machine` would hold a borrow of
itself). Mutants (MEASURED): without the flush, the code test fails;
with a view that leaves the RAM out (one id for all), both reuse tests
fail and the Miri test is UB again. After the fix all pass, the Miri
test under Stacked and Tree Borrows. miri-fast.yml also watches
core's accel.rs now (`rust/jit/src/**` covers lower/).

**`JitMemory` is `unsafe`** (Granny's review). Safe `Accelerator::run`
dereferences whatever `ram_page` gives and relies on no two RAMs
sharing a `ram_id`, so a safe impl could break either with no `unsafe`
anywhere: her `Bus` wrapper whose `ram_page` gives `0x1000` segfaulted
through `Jit::with_threshold(1)` (MEASURED by her). The trait is
`unsafe`, its contract in a `# Safety` section, and `Bus`'s `unsafe
impl` says why it keeps it (pages never freed while the RAM lives; a
fresh id). Her wrapper is the trait's `compile_fail` doctest: before
the change it compiled ("compiled successfully, but marked
compile_fail"), after it is refused, and with `unsafe impl` it
compiles, so it fails only for the missing `unsafe` (MEASURED).
`RamId::fresh` is `pub(crate)`: nothing outside core calls it.
`RamId`'s `Default`, which `TryteRam`'s derive needs, still makes one
in public, which is harmless: a fresh id cannot collide; sharing one,
which `Copy` allows, is what the unsafe impl promises not to do.

**For PR 3 and 4** (TRACED unless marked):
- On a `Port`, the RAM id is the shared `PackedRam`'s, so all of its
  Ports report one id. That is right for page pointers, one RAM, and
  each hart's `Jit` keeps its own blocks (REASONED).
- `RamView`'s fields are TryteRam's (code pages, others' reservations
  from a table); the packed lowering needs code-mark checks inline on
  stores instead (survey decision 5).
- `cleared` comes back with its first caller, as above.
- Older than this PR: a hart moved to another bus keeps its
  `CodeCache`, which `code_writes` invalidates and the RAM id does
  not. `Machine` cannot move a hart today.

**The CLIF snapshot**, committed first, on unchanged code (1d3e3c5):
jit/src/clif.rs, a test-only module, compiles five programs (loads,
stores, arithmetic, system instructions, and code at a page's end) and
compares the Cranelift IR of every function built with
tests/clif/tryte.clif, line by line, the calling convention and the
tlut table addresses normalised. `UPDATE_CLIF=1` rewrites it. It
passes at every commit since. A one-instruction mutant in a moved arm
(`lw`'s `sload16` offset -2 to -4 in lower/tryte.rs) fails it at line
217 (MEASURED).

**No behaviour change** (MEASURED at 33dcaf6, earlier at ac18751;
the gates again at db9d1b2, after the review's changes, 933 tests, and
at 25a0045, 934).
Gates: fmt, clippy `--workspace --all-targets -D warnings`, `cargo
test --workspace` (931 tests at 33dcaf6), `cargo test --release -p
detrytus-parallel --lib`, the WebAssembly build with rustup's stable,
the three miri-fast steps (under Stacked and Tree Borrows at
db9d1b2), actionlint. The 33 example runs print the
same as 25459fa (`diff` of the transcripts). trylobite 9a1d1df in a
scratch worktree, built by each binary, its image unpinned: boot
783,875 steps and the benchmark's run 162,241,403, JIT and `--no-jit`,
the same console and stderr (historical: not comparable with the
pinned figures below); trykern.s, fsd-rust.s and ipd-rust.s byte-identical; all 64
programs on the image the same. The images differed (3,964 bytes at
ac18751, 4,600 at 33dcaf6) because tryfs stamps nodes with the wall
clock unless `TRYFS_TIME` is set: two such builds by the same base
binary differ by 3,939 bytes (MEASURED by Granny). With
`TRYFS_TIME=1767225600`, base and the branch give byte-identical
disk.img, trykern.s, fsd-rust.s and ipd-rust.s (MEASURED by Granny at
67eee5e, and here at db9d1b2), and the same console and stderr: boot
850,387 steps and the benchmark 162,320,961, JIT and `--no-jit`
(MEASURED here). These are the gate's figures from now on, the image
built by `TRYFS_TIME=1767225600 make disk kernel` (1767225600 is
benchmark.py's `CLOCK`).

Why the counts moved (TRACED and MEASURED by Granny): tryfs keeps
relatime (crates/tryfs/src/ops.rs:482, `Fs::accessed`,
`past_changes`). Unpinned, the files carry the December 2026 build
date, after the guest's clock (1767225600), so a read never writes an
atime; pinned to 1767225600, each file's first read writes one and
commits it. Boot by `TRYFS_TIME`, the console the same in both:

| `TRYFS_TIME` | boot steps |
|---|---|
| 1800000000 | 783,875 (the unpinned count, exactly) |
| 1767225600 | 850,387 |

The benchmark's +79,558 has the same cause (REASONED). trylobite
should pin `TRYFS_TIME` in its own build; that is for Eelco to decide.
`run` is 716 instructions at db9d1b2 as at 33dcaf6, and the
JIT's and core's out-of-line functions are the same set (`nm`), so the
review's changes did not need a speed rerun.

**Speed.** MEASURED on an Apple A18 Pro, trylobite 9a1d1df's image, as in
PR 1: interleaved pairs, order alternating, only the detrytus process
timed under `/usr/bin/time -l`, against a 25459fa release build;
"control" is that build against a copy of itself, run beside each
set. Per-pair ratio medians, the first pair left out (in brackets, how
many pairs ran more instructions than the base):

| workload | build | pairs | wall | instructions | cycles |
|---|---|---|---|---|---|
| benchmark, JIT | ac18751 | 13 | 0.9339 | 0.9983 (0/13) | 0.9213 |
| the same | control | 13 | 0.9705 | 1.0001 (7/13) | 0.9127 |
| benchmark, `--no-jit` | ac18751 | 19 | 0.9981 | 0.9998 (5/19) | 0.9986 |
| the same | control | 19 | 0.9602 | 0.9998 (4/19) | 0.9909 |
| boot, JIT | ac18751 | 59 | 1.0126 | 1.0027 (51/59) | 1.0029 |
| the same | control | 59 | 1.0006 | 0.9996 (29/59) | 0.9967 |
| benchmark, JIT | 33dcaf6 | 13 | 0.9027 | 0.9951 (0/13) | 0.9143 |
| the same | control | 13 | 0.9029 | 0.9998 (4/13) | 0.9016 |
| benchmark, `--no-jit` | 33dcaf6 | 19 | 0.9871 | 1.0000 (7/19) | 0.9936 |
| the same | control | 19 | 0.9928 | 0.9999 (7/19) | 0.9981 |
| boot, JIT | 33dcaf6 | 59 | 0.9944 | 0.9993 (16/59) | 0.9991 |
| the same | control | 59 | 0.9944 | 0.9999 (24/59) | 0.9978 |

Wall time and cycles move as much in the controls (the benchmark's
control ran 10% faster than its own base: the machine's load, 2 to 6,
not the code), so instructions are the measure; their IQRs were 0.0003
to 0.0043.

**Boot ran 0.27% more instructions at ac18751.** Bisected (MEASURED,
21 runs per build, round robin, medians against 25459fa): 1d3e3c5
1.00002, 5c62626 (the refactor) 1.00117, ac18751 (the fix) 1.00268;
`--no-jit` 0.9996 to 0.9999 for all, so the interpreter was not it.
Not the work added: a scratch counting build showed boot calls `run`
99,728 times and enters compiled code 1,299 times, and a build of
ac18751 without `run`'s RAM check still ran 1.0017. It was `run`'s
setup (TRACED with objdump): with the compile path (`gather`,
`compile`, the insert) inlined into `run`, LLVM hoisted three 16-byte
constants and their stack stores into its entry, paid on every call,
most of which return at the first check. The generic code moved the
inlining, and the fix's flush grew the function: `run` was 1,513
instructions at 25459fa, 1,583 at 5c62626, 1,678 at ac18751. Compiling
is once per block, so 33dcaf6 moves it to a `#[cold]`,
`#[inline(never)]` method, `add`: `run` is 716 instructions, and boot
runs 0.9990 of 25459fa's instructions in the bisect harness, 0.9993 in
the gate above. `nm` otherwise (TRACED): the same out-of-line helpers
as 25459fa, now `::<Bus>`; `Hart::jit_page`, `jit_view` and `Views`'
drop now inline; the lowering (`<TryteRam as Lower>::access`,
`find_page`) is out of line, on the compile path only.

### 2026-12-15 · The JIT on packed RAM (#114, stage 5, PR 3)

`run --ram packed` compiles hot code as the default layout does: the
packed lowering (rust/jit/src/lower/packed.rs), decisions 5 to 7 of
the stage 5 survey as approved. `--threads` still refuses the JIT
(PR 4). Rounds mode on `TryteRam` compiles the same code as before
(tests/clif/tryte.clif unchanged) and is no slower (below).

**As built.**
- `Bus<PackedRam>` is `JitMemory` (an `unsafe impl`, its SAFETY
  comment covering pointer validity and the id; the bus owns its RAM,
  so the trait contract's clause for a RAM threads share, which says
  that is sound only by the host's single-copy atomicity, is PR 4's
  Port's to argue). `Layout = PackedRam`; `ram_page` gives the page's first
  word (`PackedRam::jit_page`, allocating the page if need be), for
  loads and stores alike; `ram_view` adds nothing (no page stops
  qualifying); `ram_id` is the PackedRam's own (`jit_id`), so every
  handle to one RAM, as parallel mode's Ports will hold, gives one id.
  `RamView` was not widened. `Page` is `repr(C)`, and `packed::jit`
  gives compiled code the lane width, the epoch threshold and the
  marks' offsets, so the encoding stays in packed.rs.
- Decision 7: loads, and stores of a whole word, are plain aligned
  64-bit accesses (`MemFlags` trusted), lanes decoded inline with
  shifts. A word's index is the aligned-word test's own product (for
  a multiple of 3, `(offset + PAGE/2 + 2) * INV3` is the index plus 1),
  and a tryte's is `(i * 43691) >> 17`, exact over a page (a unit test
  checks every index). `opt_level` stays `none`, which is what keeps
  these plain accesses single host accesses (a comment says so).
- Decision 6: `st`, `bst`, `bstn` and `bstnh` swap one tryte at a time
  in an inline `atomic_cas` loop, keeping the other lanes and never
  writing an epoch. Binary stores reach at most two words; both are
  checked before any tryte is stored, so in rounds mode a store the
  core must make is made whole by it (under threads, see PR 4 below).
- Decision 5, (a) kept (measured below): before storing, compiled code
  tests the word for an epoch and for a current code mark (the page's
  `code_at` against the count, and the word's bit). Either sends the
  store down the existing slow path, the store helper, as a page miss
  does: the core clears the epoch and counts the break (the helper
  ends the run), or counts the code write (the helper ends the block).
  No new helper, and no `cleared` hook: PR 4's Port store is the slow
  path there, so the hook stays with PR 4.
- The count the marks are checked against is `Ctx::code_writes`, the
  value `run` already compares before each call (`self.writes`). In
  rounds mode it cannot move during a call: every helper that may
  write memory ends the block when it moved, and a system instruction
  ends the run (TRACED, lib.rs `helper_store`, `helper_memory`,
  `helper_system`), and no page's `code_at` is ever above it. The test
  is `code_at >= count`, not `==`: under threads another hart may move
  the count and decode the word again during the call, and with `==`
  a store over that fresh mark went inline and counted nothing
  (Granny's review, I1); with `>=` it goes to the core, whose test is
  exact. In rounds `>=` is `==`: the same steps, packed.clif differs
  in its 13 compares only, and the packed-JIT benchmark runs 0.9999 of
  the instructions of the tree before (11 pairs, 4 higher; control
  1.0000; MEASURED, and 0.9999 by Granny).

Differences from the survey: the mark and epoch checks come before
the store and reuse the slow path, rather than a cold helper after
it; binary stores swap per tryte, checked up front; the count comes
from `Ctx`, not a fixed address. The first version did embed the
count's address (`JitMemory::code_writes_ptr`, the count moved to an
allocation of its own, as #173's rule wants), and it cost parallel
mode's interpreter 0.25% more instructions (`--threads --no-jit`, 6/6
pairs; with the count inline again 1.0002, control 1.0000; MEASURED),
so it was replaced before review (the history folded since).

Two inlining shifts, both from a second `Jit` instantiation (TRACED,
`nm` on both release builds): LLVM stopped inlining
`Hart::jit_view::<Bus>` and `Views::get` into `Jit::run`, called on
every entry to compiled code. The tryte benchmark with the JIT ran
1.0040 of 89e1538's instructions (13/13 pairs), then 1.0006 with
`#[inline]` on `jit_view` (7bf4aff); `Views::get` keeps its usual case
(the last view again) inline and the rest in a cold `switch`
(1a8531f), and the benchmark runs 0.9989.

**Tests** (each seen to fail first, by a mutant where the code
already existed; MEASURED):
- same.rs runs every case on both layouts: compiled against
  interpreted on the layout, and against TryteRam's compiled run
  (state and output). The reservation test is generic over the RAM.
- tests/packed.rs: a store over decoded code counts a code write at
  each width and lane, and one beside it none; the same after a code
  write and a fresh decode (the count as it stands); tryte stores in
  each lane, the others kept; stores at a page's edges; a store over
  an epoch breaks the reservation and ends the run.
- lib.rs `marks_newer_than_the_call` (Granny's): a store over a word
  decoded again at a count newer than the call's counts a code write.
  It failed with `==` (`left: 1, right: 2`) and passes with `>=`.
- lockstep.rs: each program compiled on PackedRam ends where
  TryteRam's compiled run does, snapshot for snapshot, with as many
  instructions compiled; the parked-harts case on both.
- reuse.rs on both layouts; `a_ram_has_its_own_id_and_its_handles_share_it`.
- tests/clif/packed.clif pins the IR; a mutant (`CODE_AT + 8`) fails it.
- Mutants of the lowering, each failing at least one test: no code
  check; the count read from `Ctx::stop` (only the fresh-decode test
  and the snapshot catch it); no epoch check (also two lockstep
  tests); a tryte load or store in lane 0; a tryte store keeping no
  lanes; a binary store across a page's edge inline; a word store's
  lanes swapped.
- Miri: core/tests/packed_jit_pointers.rs models the kept page
  pointer around the bus's stores, block runs, `lr`/`sc`, marks, a
  second page pointer and a move of the bus; the JIT's
  `helpers_leave_a_packed_page_slot_good` does it through the real
  helpers. Both pass under Stacked and Tree Borrows. miri-fast runs
  the new test and now watches packed.rs.
- The `Machine<PackedRam>` compile_fail doctest is now a passing one;
  a stand-in RAM with no lowering keeps the refusal pinned (its error
  `Bus<Other>: JitMemory` not satisfied, E0277, checked by hand), with
  a twin that compiles without the JIT.

**Gates** at 3e75d04, all passing: fmt; clippy `--workspace
--all-targets -D warnings`; `cargo test --workspace` (949 tests);
`cargo test --release -p detrytus-parallel --lib`; the WebAssembly
build with stable first on PATH; the miri-fast steps under Stacked
and Tree Borrows with nightly first on PATH; actionlint. Every commit
of the branch builds and passes clippy and the tests.

**Steps** (MEASURED against 89e1538, before review and again at
3e75d04): trylobite 9a1d1df in a
scratch worktree built by the branch's binary with
`TRYFS_TIME=1767225600 make -B disk kernel`: disk.img byte-identical
to base's; trykern.s, fsd-rust.s and ipd-rust.s identical but for the
build's temporary directory name in their comments, which differs per
checkout. Boot 850,387 steps and the benchmark 162,320,961, with the
same console and final disk image, in all six runs: tryte and packed,
JIT and `--no-jit`, and base's two. The 33 example runs print the
same as base's, and packed with the JIT matches tryte with the JIT in
all 11 programs.

The benchmark needs `TRYFS_TIME` exported to its run too, not only to
the build: benchmark.py stores the words file with `fs.py put`, which
stamps it with the host's date unless pinned. Unpinned the run takes
162,416,828 steps on base and branch alike (MEASURED). trylobite now
pins it by default (trylobite #306, fd20553, which stamps images
2026-01-01).

**Speed.** MEASURED on an Apple A18 Pro, before review (the tree of
1a8531f), trylobite 9a1d1df's
image, as in PR 2: interleaved pairs, order alternating, the detrytus
process alone under `/usr/bin/time -l`; per-pair ratio medians, the
first pair left out, against an 89e1538 release build ("control": that
build against a copy of itself). In brackets, how many pairs ran more
instructions than the first build named.

| workload | builds | pairs | wall | instructions | cycles |
|---|---|---|---|---|---|
| benchmark, JIT | branch / base | 13 | 0.9754 | 0.9989 (0/13) | 0.9620 |
| the same | control | 13 | 1.0000 | 1.0001 (8/13) | 1.0010 |
| benchmark, `--no-jit` | branch / base | 11 | 1.0055 | 1.0002 (8/11) | 1.0043 |
| boot, JIT | branch / base | 39 | 1.0000 | 0.9992 (5/39) | 0.9960 |
| boot, `--no-jit` | branch / base | 39 | 1.0000 | 0.9999 (18/39) | 1.0057 |
| boot, JIT | control | 39 | 1.0000 | 1.0001 (21/39) | 0.9998 |
| `--threads --no-jit` | branch / base | 7 | 0.9898 | 1.0003 (6/7) | 0.9765 |
| the same | control | 7 | 1.0021 | 1.0000 (3/7) | 1.0003 |
| benchmark, `--ram packed --no-jit` | branch / base | 9 | 0.9860 | 1.0073 (9/9) | 1.0054 |

Boot takes 40 ms, below `time`'s resolution, so its wall time says
nothing; instructions are the measure throughout, IQRs 0.0003 to
0.0017.

Packed `--no-jit` runs 0.73% more instructions, and only instructions
moved. With the JIT's helpers instantiated for `Bus<PackedRam>`,
`Hart::fetch`, `PackedRam`'s `store`, `mark_code`, `copy_trytes` and
`fill_trytes` left their callers (TRACED, `nm`), and so did
`Bus<PackedRam>`'s `read`, `write`, `load_reserved`, `update` and
`store_conditional` (and `PackedRam`'s), and a
second `Mmu::translate` (TRACED by Granny): the shape TryteRam's
interpreter has always had. Granny MEASURED it over 16 pairs:
instructions 1.0073 and 1.0075, cycles 0.9834 and 0.9905, wall 0.9674
and 0.9945. `#[inline]` on `store`, `mark_code`, `copy_trytes` and
`fill_trytes` brings instructions back to 1.0002 but costs cycles
1.0081 to 1.0112 and wall 1.0055 to 1.0075 against this branch
(MEASURED by Granny, load average 3 to 6), so the code stays as it
is. The Port's path, parallel mode's, is the same size as base's and
runs at 1.0003 above.

Packed with the JIT, the same binary:

| workload | against | pairs | wall | instructions | cycles |
|---|---|---|---|---|---|
| benchmark | packed `--no-jit` | 7 | 0.6602 | 0.6654 | 0.6832 |
| benchmark | tryte, JIT | 11 | 1.0161 | 1.0109 | 1.0110 |
| boot | tryte, JIT | 29 | n/a | 1.0367 | 1.0284 |
| spin loop | packed `--no-jit` | 11 | 0.1273 | 0.1641 | 0.1303 |
| spin loop, tryte | tryte `--no-jit` | 11 | 0.1171 | 0.1454 | 0.1210 |
| spin loop | tryte, JIT | 11 | 1.0769 | 1.0976 | 1.0652 |

The spin loop is the survey's: `lw`, `add`, `sw`, `addi`, `addi`,
`bne` over 3,000 words, 3,000 times, one hart. Packed keeps the JIT's
gain: 7.9 times as fast as packed `--no-jit` in wall time (tryte 8.5),
6.1 times fewer instructions (tryte 6.9).

**Decision 5** (MEASURED before review, against variant (b) built on
the same tree:
store slots only for pages with no current marks, a count of pages
that gained marks in the view, no inline check):

| workload | (b) / (a) | pairs | wall | instructions | cycles |
|---|---|---|---|---|---|
| benchmark, packed JIT | | 11 | 1.0584 | 1.0573 (11/11) | 1.0617 |
| the same | (a) control | 11 | 0.9821 | 0.9997 (1/11) | 0.9937 |
| spin loop | | 11 | 0.9286 | 0.9503 (0/11) | 0.8634 |

(a) costs nothing on the benchmark: it is 5.7% cheaper than (b), far
from the 1% that would have switched to (b). On the spin loop, all
stores to a code-free page, (b) is 5% fewer instructions and 14% fewer
cycles: that is the check's own cost where it never fires. Why (b)
loses on the benchmark is REASONED, not measured: every store to a page
holding current marks takes the helper under (b), and in trylobite
code and data share pages. The first measurement, before the
redesign, agreed (1.0625 and 1.0636).

**For PR 4** (REASONED unless marked):
- The Port's `JitMemory`: forward `ram_page`, `ram_view` and `ram_id`
  to the shared `PackedRam` (`jit_page`, `jit_id`); the lowering's
  accesses are already the ones `Relaxed` atomics make, and its tryte
  stores a CAS loop.
- I2 (Granny's review, Important, PR 4's to fix): a binary store can
  write a tryte twice under threads. Its CAS loop bails out mid-store
  when the second word gains an epoch (another hart's `lr` after the
  up-front check), and `helper_store` then runs `jit_binary_write`,
  which writes all n trytes again, those already swapped included.
  Between the two writes another hart can store the same tryte, and
  the redo overwrites it: hart B's `lt r1, X` (sees a), `st X, b`,
  `lt r2, X` can give r2 = a, which isa.md 5.5's rule 1 (coherence)
  forbids. Binary stores may tear, but a tryte written twice is not
  tearing. Safe in rounds mode (TRACED: one thread, no `lr` between
  the check and the stores). The long-lived fix, the survey's shape:
  the CAS writes through an epoch and clears it, as
  `PackedRam::store_tryte` does, and a cold helper afterwards counts
  the break, ends the run and calls `cleared` on a Port; the bail-out
  on the first word, before any tryte is stored, can stay.
- Tests PR 4 needs for it: a threaded CoWR stress test (the sequence
  above), and a threaded lost-update test with harts on different
  lanes of the same words. Granny's mutant m2, a failed CAS counted as
  a success, survives every behaviour test today.
- Under threads `Ctx::code_writes` can be older than the RAM's count
  during a call; marks made at a newer count send the store to the
  core (`>=`, above), which checks it exactly.
- `cleared` comes with the Port's slow path and the I2 fix above.
- Pre-existing, optional (REASONED by Granny): the core's `is_code`
  (packed.rs) loads `code_at` and then the count, both `Relaxed`, and
  compares with `==`; under threads it can see a fresh `code_at` with
  an older count and miss a code write. The interpreter has had this
  since stage 2 (best effort). `>=` there, as in the lowering, closes
  it and is the same in rounds.

### 2026-12-15 · `run --profile`: steps per function (#179)

Decided with the owner: self steps per pc, named by the nearest label at
or below it (a compiler's local labels left out, so their code is
the function's before them), split by ring with `--trace`'s tags, harts merged with a total
line per hart, text only, written to the file at the end. User code (ring
-1, translated) is keyed by the translation root as well, and named from
`--symbols ROOT=FILE` (ROOT required, once per space), any file `run` loads, normally the program's
`.dti` from the trylobite build; rows it does not name print
`space N, 0xADDR`. Details: `docs/profile.md`.

- **The ring is -1 for user code**, not +1 (isa.md 8.1; the issue's
  wording had them the other way round). Ring +1 never translates, so
  code that runs with translation off, at any ring, is named from the
  loaded images' labels: physical is the link address there.
- **A profiled run steps one at a time, like `--trace`.** The ring and
  the address space are read from the harts before each step, which is
  exact (an interrupt takes its own step). The alternative was to carry
  them on `Event::Execute`, or to report a mode change as an event, so
  that the harts run in chunks. MEASURED (9 interleaved runs, medians,
  `--no-jit`, a 80M-step loop, Apple M-series): either costs
  every run, profiled or not, 1.5 to 4% in the interpreter's fetch loop,
  from how LLVM then lays out `Machine::fast_rounds`, though the loop
  itself is untouched (a rebuild of the unchanged tree measures the same
  as the base, so it is not noise, and padding the CLI crate alone moves
  nothing). Stepping one at a time leaves the core's hot path as it was
  (the only core change is `Hart::space`, which measures the same as the
  base) and costs the profiled run about 20x (330 ns a step). If that
  proves too slow for suite-sized workloads, the mode-change event is the
  way, at that cost.

### 2026-12-16 · The JIT under `--threads` (#114, stage 5, PR 4)

`run --threads` compiles hot code: each hart's thread runs a
`Jit<Port>` of its own, on by default, `--no-jit` as before. The scope is the stage 5
survey's PR 4 (section 7) as approved, with PR 3's "For PR 4" list. One PR, Part A (the lowering's fixes, each
testable in rounds mode or on a Port-like memory) before Part B (the
Port, the threads loop, the CLI), at the coordinator's direction: the
I2 fix is proved only by Part B's threaded tests.

**As built.**
- `unsafe impl JitMemory for Port` (port.rs): `Layout = PackedRam`;
  `ram_id` and `ram_page` forwarded to the shared RAM (`jit_id`,
  `jit_page`), so every Port on one RAM gives one id and one pointer a
  page; `ram_view` adds nothing (`RamView::NONE`, new, which `Bus`'s
  PackedRam impl now uses too); `cleared` wakes the harts in `wrs`, as
  `after_store` does. The SAFETY comment carries the threads argument
  (REASONED): compiled code's accesses are foreign code, each one
  aligned 64-bit load, store or compare-and-swap of the one host word
  holding the tryte, single-copy atomic on x86-64 and arm64 and the
  instruction a `Relaxed` atomic compiles to; Cranelift at `opt_level`
  "none" neither splits, merges nor moves them.
- One `Jit<Port>` per hart thread, made on the thread
  (`Parallel::use_jit(hot)`; detrytus-parallel now depends on
  detrytus-jit, so its MSRV is the JIT's, 1.97). Before each
  interpreted step the thread asks it to run, with a budget of
  `min(quiet_steps, 4096)` (`RUN_STEPS`); compiled steps count toward
  `CLOCK_STEPS`; a decline interprets 8 steps (`DECLINED_STEPS`, as
  rounds mode). The interrupt lines and the halt are loaded before
  each run, so the cap bounds how late they are.
- Invalidation: the global `code_writes` stays a best effort. The hart
  counts the times `fence.i` dropped its decoded code
  (`Hart::code_drops`), and the JIT drops its blocks when that moved.
  It looks once a `run` call, not before each block, and only on a
  memory where code may be stale (`JitMemory::STALE_CODE`, required,
  true for the Port): `fence.i` is never compiled, so only the
  interpreter moves the count, between calls (below, Speed).
- `fence`: compiled in place on packed RAM only (`Lower::FENCE`), as a
  helper calling the memory's own `fence` with the decoded sets (the
  interpreter's `fence_sets`). Tryte RAM keeps Class Other: tryte.clif
  is byte-identical to e229643. Packed rounds compiles it too: rounds'
  `Bus::fence` is an inlined no-op, trylobite's benchmark runs no
  `fence`, and it keeps rounds packed the deterministic test bed of the
  threads lowering (packed.clif changes with it and with I2). The
  packed JIT benchmark runs the same steps.
- AMOs, `lr`, `sc`, CSRs and `tret` stay on `jit_system` and end the
  run. Its clock: on a memory with the host's clock
  (`JitMemory::HOST_CLOCK`, the Port) a compiled CSR access no longer
  advances `time` by the block's steps and puts it back; `instret` is
  still restored.
- I2, the long-lived fix: each tryte a compiled store writes (a tryte
  store, or a binary store's span) swaps its lane by compare-and-swap and writes through an
  epoch, clearing it in that same access, as `PackedRam::store_tryte`
  does; if it cleared one, a cold block calls `cleared` (the hart counts
  the break, the memory wakes `wrs` sleepers) and ends the run. Binary
  stores no longer check epochs up front (marks still), so no store is
  redone after some trytes landed. `sw` still sends a word with an
  epoch to the core. `cleared` is back on `JitMemory`.
- Core `is_code` and the DMA check use `>=` (`PackedRam::current`),
  loading `code_at` before the count as before.
- The CLI's refusal is gone; platform.md, README and AGENTS.md say the
  JIT runs under `--threads`.

**Differences from the survey.** The drop count is checked once a call
and gated by `STALE_CODE` (measured, below). `Hart::fetch` is split
into an inlined cache hit and a cold, out-of-line miss (below). The run cap
was measured and left at 4,096.

**Tests**, each watched failing (MEASURED):

| test | fails against | how often |
|---|---|---|
| tests/jit.rs lost updates: 3 harts on lanes of the same words, `st` and overlapping `bst` | Granny's m2 (a failed CAS taken as a store) | 10 of 10, 2,990 to 18,290 lost |
| tests/jit.rs CoWR: one `bst` a round, another hart reserving, a third `lt`, `st`, `lt` | the lowering before the I2 fix | 5 of 5, 425 to 722 bad rounds |
| tests/jit.rs `fence.i` after another hart's code write | the Port's count made to miss and the drop count ignored | 3 of 3; with only the count missing it passes |
| tests/jit.rs one hart on its thread, compiled and interpreted, against rounds packed compiled (exit, instret, memory) | the loop retiring `ran / 2 * 2` | yes |
| src/tests/mapping.rs, the JIT's twin: each fence, AMO, `lr`, `sc` makes the interpreter's calls | a compiled fence losing its sets | yes |
| src/tests.rs a compiled tryte store wakes a `wrs` sleeper | `Port::cleared` waking nobody | yes (first version passed: its store went through the core, the page not yet known; fixed by a store to the page first) |
| tests/guests.rs, every test also compiled (`compiled::`) | the Port giving compiled code the wrong page | 3 of 24 |
| jit/tests/port_like.rs (Part A): wake once, fence in place, `fence.i` after a missed count, the host clock | each fix's mutant | yes |
| CLI golden "threads runs with the JIT"; every example under threads with the JIT too | the old refusal | yes |

The `fence.i` guest test first passed with every mutant: after
`fence.i` the JIT declines and 8 steps are interpreted, which covered
the call. Padding past them made it fail.

Miri: src/tests.rs models the page pointers a Port gives, used as
compiled code does (Relaxed loads, a SeqCst CAS that clears the epoch)
while another hart's Port, moved to its own thread, stores to the same
words. It passes under Stacked and Tree Borrows; a plain write in place
of the CAS is reported as a data race. miri-fast runs it and watches
port.rs and src/tests.rs; miri.yml already watched `rust/parallel/**`.

**Lateness** (MEASURED, a scratch harness on detrytus-parallel, a hart
spinning in a compiled loop, 300 samples a run, 3 runs, load average
about 6.7):

| | interpreted | compiled |
|---|---|---|
| timer, median / p99 / max (us) | 2 / 5 / 5 to 39 | 0 to 1 / 5 to 6 / 9 to 16 |
| doorbell, median / p99 / max (us) | 0 / 0 to 15 / 5 to 35 | 0 / 0 to 19 / 4 to 60 |

Compiled is no later; the tails are the host's scheduling either way.
The cap stays 4,096.

**Rounds unchanged** (MEASURED, HEAD 5ea6cb2 against e229643, both
release builds; trylobite 9a1d1df built with `TRYFS_TIME=1767225600
make disk kernel`, `TRYFS_TIME` exported for the run): tryte.clif
byte-identical; boot 850,387 steps and the benchmark 162,320,961, with
identical output, tryte and packed, JIT and `--no-jit`; the 11 examples
in 4 configurations (44 runs) give the same output as on e229643.

**Speed, rounds.** MEASURED on an Apple A18 Pro (2 performance and 4
efficiency cores; load average 1.4 to 2.4, other work running): fresh
release builds of e229643, of this PR, and of a copy of e229643 as the
control, each in its own worktree and target directory; every round
runs each build once, in a random order; the detrytus process alone
under `/usr/bin/time -l`; medians of per-round ratios against e229643,
in brackets the rounds this PR was higher.

| run | rounds | instructions | cycles | wall | control cycles |
|---|---|---|---|---|---|
| benchmark, JIT | 11 | 1.0059 | 0.9855 (0/11) | 0.9915 | 0.9984 |
| benchmark, `--no-jit` | 11 | 1.0261 | 0.8254 (0/11) | 0.8331 | 1.0015 |
| benchmark, packed JIT | 11 | 1.0063 | 0.9894 (0/11) | 0.9915 | 0.9993 |
| benchmark, packed `--no-jit` | 11 | 1.0296 | 0.9448 (0/11) | 0.9502 | 1.0010 |
| boot, JIT | 17 | 1.0167 | 0.9710 (3/17) | n/a | 1.0002 |
| boot, `--no-jit` | 17 | 1.0218 | 0.9737 (4/17) | n/a | 1.0006 |
| boot, packed JIT | 17 | 1.0192 | 0.9848 (4/17) | n/a | 1.0011 |
| boot, packed `--no-jit` | 17 | 1.0238 | 0.9680 (2/17) | n/a | 1.0041 |
| `--threads --no-jit`, 1 hart | 7 | 1.0141 | 0.9326 (0/7) | 0.9641 | 1.0002 |
| `--threads --no-jit`, 3 harts | 7 | 1.0193 | 0.9468 (0/7) | 0.9742 | 0.9963 |

Boot takes 30 to 40 ms, below `time`'s resolution, so its wall time
says nothing. More instructions, fewer cycles: the instructions are the
fetch split's (below). Before it (ee9c4ec) tryte ran 1.0000 to 1.0002
times e229643's instructions, packed JIT 1.0004.

The `--no-jit` row is not a 17% gain. e229643's own `--no-jit`
benchmark moves between two levels on this host, about 18.2 and 21.1
billion cycles (4.9 and 6.0 s), each steady for minutes and both copies
of it together. This PR's moves too, less: 17.4 to 18.3 billion
(MEASURED, my runs and Granny's). Against e229643's faster level (18.19
to 18.58 billion) it measured 0.96 to 0.99; Granny's fresh rounds gave
a median of 0.9926, 1 of 7 rounds higher. Why the levels move is not
known; the out-of-line `fetch` e229643 calls on every step is a guess,
not traced.

That level is also why the figures for the fetch split without
`#[cold]` disagreed. Mine put it below e229643 everywhere (tryte
`--no-jit` cycles 0.9711 one day, 0.8406 the next). Granny measured it
above e229643: tryte JIT 1.0129, tryte `--no-jit` 1.0305, packed JIT
1.0308, and against e229643's faster level 1.028 for tryte
`--no-jit` (6 of 7 rounds higher), a real slowdown. The builds were not
the cause: their code (`otool -t`) is byte
for byte that of fresh matched builds, which measure as mine did. With
`#[cold]`, Granny and I agree that no configuration is slower than
e229643. Her figures: tryte JIT 0.9819, tryte `--no-jit` 0.9938,
packed JIT 1.0019, packed `--no-jit` 0.9997, and `--threads --no-jit`
0.928 at 1 hart and 0.953 at 3. Measured here with `#[cold]` against
without, the cold build is lower in every benchmark row: tryte
`--no-jit` 17.4 against 17.7 billion cycles, `--threads` JIT 0.9992
and 0.9884 at 1 and 3 harts.

Two regressions found and fixed on the way (TRACED with `nm` and
disassembly diffs):
- **The drop count, per block** (first cut of 3e078d1): tryte JIT
  +0.09 to 0.12% instructions. Under fat LTO, while every `Memory` in
  the binary answered `fence_i` false, LLVM proved the count constant
  and removed the check; the Port broke that proof. Fixed by ee9c4ec
  (once a call, `STALE_CODE`), and a `debug_assert!` in `Jit::run`
  catches a memory that drops code without saying `STALE_CODE`.
- **`Hart::fetch` out of line on hart threads.** With the JIT's callers
  (`code_address`, `jit_fetch`) instantiated for the Port,
  `fetch::<Port>` left `execute`, as it long had for rounds' buses:
  `--threads --no-jit` ran 4.8 to 5.2% more instructions and 3.5 to
  5.8% more wall time than e229643 at 1, 3 and 6 harts (5 of 5 pairs
  each). Fixed by splitting it: the cache hit `#[inline(always)]`, the
  rest `fetch_miss`, `#[cold]` and `#[inline(never)]`, starting over
  from the top (the table above). Variants Granny measured and
  rejected: the split for the Port alone (+5 to 16% cycles in rounds),
  and an `#[inline(never)]` wrapper for the JIT's callers (leaves the
  Port's `fetch` out of line).

**Threads** (MEASURED, trylobite's boot and benchmark, 1, 3 and 6
harts, JIT and `--no-jit`; the speed table before `#[cold]`, which
moves the JIT's cycles by 0.9992 and 0.9884 at 1 and 3 harts): all 12
runs exit 0; the benchmark's `wc` prints `9971 9971 75582` in each;
boot output is the same JIT and `--no-jit` at each hart count (it
differs from rounds mode only in the timer interrupt count and the DHCP
and NTP lines, which follow the host's clock).

Under threads a run's steps, timing and output vary by design: the
clock is the host's (`HOST_CLOCK`), so when the timer interrupts and
when services start move from run to run. Correctness is checked by the
`wc` line, not by an output digest. 28 benchmark runs (e229643, this PR
with and without `#[cold]`, 1 and 3 harts, JIT and `--no-jit`, twice
each) gave 22 distinct outputs, all exit 0, each printing `9971 9971
75582` once, each with dhcp and sshd started once, six processes exiting
with code 0 and four killed at shutdown, as in rounds mode. Only the
process numbers, how the services' lines interleave with the shell's,
the `harts:` line and the timer interrupt count differ (MEASURED).

JIT against `--no-jit`, benchmark, 5 interleaved pairs:

| harts | `--no-jit` wall | JIT wall | JIT / `--no-jit` | CPU, `--no-jit` / JIT |
|---|---|---|---|---|
| 1 | 4.62 s | 3.87 s | 0.838 | 3.69 / 2.70 s |
| 3 | 4.47 s | 4.32 s | 0.966 | 4.30 / 3.95 s |
| 6 | 4.55 s | 4.37 s | 0.960 | 4.39 / 4.07 s |

Compile time per thread (MEASURED, an instrumented build of e215530
with the drop count per block, benchmark): one hart compiles 614 to 617
blocks in about 397 ms; at 3 harts the threads compile 225 to 559 each,
113 to 329 ms, about 700 to 734 ms in all; at 6 harts (4 threads
compile) 11 to 304 ms each, about 700 to 735 ms in all. Rounds mode's
one JIT: 1,037 blocks in 554 ms. Each thread compiles the code it runs
again: the gain at 3 and 6 harts is small because most of the guest's
work is shell and kernel code every hart runs.

**For PR 5 and stage 6** (REASONED unless marked):
- One code cache for all harts (stage 6): per-hart JITs compile the
  same blocks again, about twice rounds mode's compile time at 3 and 6
  harts (MEASURED above).
- The litmus tests at the Port (litmus.rs) run interpreted; compiled
  litmus runs, with stores and fences from compiled code, are not
  written.
- The CLI tests check output under threads with the JIT, not that the
  JIT ran; a `--stats` line counting compiled steps would let them.
- The global `code_writes` stays a best effort under threads; `fence.i`
  is the guest's guarantee (isa.md), and the drop count keeps it.
- Packed JIT runs 0.6% more instructions than e229643 (I2's CAS
  stores, the fence helper, the fetch split), in 0.9894 times the
  cycles.
- Rounds runs 0.6 to 3% more host instructions after the fetch split,
  in fewer cycles. Measure against e229643 with a control and minutes
  apart: its `--no-jit` cost moves by 16% on this host. Granny saw the
  hit's `Fetched` (128 bytes) copied through a stack slot even when
  inlined; that is the next place to look if cycles follow
  instructions again.
- The threads speed gain: harts are parked 58 to 79% of the time, and
  compiling takes about 23% of the busy time (Granny's profile).

### 2026-12-17 · Guest litmus under the JIT; compiled counts in `--stats` (#114, stage 5, PR 5)

The code of stage 5's PR 5, as the PR 5 survey proposed and Eelco
approved: one litmus table, two runners, and a count of compiled
instructions in the threads report. Labels: **MEASURED**, **TRACED**,
**REASONED**. Every figure is from this Mac, an Apple A18 Pro (2
performance and 4 efficiency cores, arm64 with LSE), release builds,
with the load average (1, 5, 15 minutes) given where timing matters.
x86-64 is REASONED only: no x86 host was available.

**One table, two runners.** rust/parallel/src/tests/litmus/guest.rs, a
child of the Port table's module, makes each case into a guest program
and runs it on hart threads with `Parallel::use_jit(1)`, so the accesses
that race are compiled code's own loads, stores and fences.
- Its one change to the Port table: `LdSt`'s closure became data,
  `Rmw::{Inc, LowTwoOnes}`, each with its Rust function and its guest
  code (Q3). The Port table passed unchanged after it.
- 25 of the 27 cases have a guest form. "MP+fence w,w+fence.i" and
  "MP+fence w,w+page walk" are printed as skipped and stay at the Port:
  `fence.i` is never compiled, and a walk needs paging, for an emulator
  property the Port case pins.
- A try is the Port's: reset, meet, shape, each hart's loads stored to
  a line of its own, meet, the leading hart reads the outcome, meet. A
  meet is `amoadd` on the meet word, a compiled poll, then `fence r,
  rw`. The AMO ends a compiled run, so the poll and the shape after it
  are one compiled function.
- The leading hart keeps a table of distinct outcomes with counts in
  RAM (at most 64). The host rebuilds each `Outcome` and judges it with
  the case's own `forbidden`, so both runners use one set of closures.
  A failed case prints its outcomes.
- A hung run is given up through `Tend::stop()` when the progress word
  the leading hart writes after each try has not moved for 20 s, as at
  the Port. MEASURED under mutant A1 (an AMO as a load then a store,
  which breaks the harness's own meets): the case and its twin were
  each given up after 20 s, "after 1 of 200000" and "after 3 of
  200000", and the test failed by name in 42.19 s. That build went on
  to the next case, so a harness broken for every case would take 40 s
  each, beyond CI's 15-minute step, losing all the output. Since
  Granny's review the first case or twin given up ends the table, and
  the test fails saying so.
- Release builds only, as the Port table, and `#[cfg(not(miri))]`:
  Miri cannot run compiled code, and the assembler reads the working
  directory.

**Choices the survey left open, and where this differs from it.**
- **Every `lr`, `sc` and AMO in a shape carries `.aqrl`**, not the
  suffixes the case's name gives. The Port is not told `aq` or `rl`
  (mapping.rs pins that), so the run is the same either way. With both
  bits each program is one isa.md 5.5 holds to the case's rule, and an
  `Op` needs no new field, which would have been a second change to
  the Port table.
- **An `sc` that fails** bumps a word, and the host fails the case, as
  the Port's `Sc` panics. The survey's outcome slot would have shifted
  the loads' slots that `forbidden` indexes.
- **`Reserve`** is the next hart's `lr`, behind one more meet, as the
  survey said.
- **A dependency** is on `sub t0, r, r`. TRACED: the JIT loads each
  operand from the register file separately (`Gen::reg`), so the `isub`
  has two values and Cranelift at `opt_level` none cannot fold it.
  On arm64 the guest registers live in memory, so a dependency runs
  through a store and a reload, which the architecture's dependency
  order covers (REASONED), as it does for the interpreter.
- **The compiled check applies to twins too.** A twin that ran
  interpreted would print a count that means nothing.

**Compiled counts (Q4).** `Report` gains `compiled`, per hart number as
`instret`. Each hart thread sums the JIT's own count of each compiled
run, the `ran` it already retires: one add a run, on the hart thread's
loop only, so rounds mode's code is untouched. Its cost was not
measured: one add per compiled run of up to 4,096 instructions, on a
count the JIT already returns, is within "nothing in rounds gets
slower" and below what a threads measurement could resolve (REASONED).
`--stats` under threads
prints it after `instret`, all 0 with `--no-jit`. The rounds line is
unchanged. tests/jit.rs and the CLI's threads tests pin both (each seen
failing first). harts.s retires too few instructions to compile at
`HOT`, so the CLI test also runs a 20,000-turn loop and asserts some
hart compiled: with the count forced to 0 it failed on "instret
0:40002, compiled 0:0" (MEASURED).

**The guard (Q2): a bound on interpreted instructions.** As first
built, a hart had to run 90% of its instructions compiled. Granny's
review showed that measures the wrong thing: the meets' polls are most
of the instructions, so a shape that is not compiled, 8 interpreted
steps a try, still shows 91 to 93%. Under J1 (a `fence` ends the block)
IRIW passed that guard at 90.2% in one run of three (the harts ranged
63.7 to 90.2%, not the 75 to 80% first written here). The check now
bounds what each hart interprets: at most 1 instruction per 100 tries
(`INTERPRETED_PER_100_TRIES`), 2,000 for a case's 200,000. A correct
build's leading hart interprets 8 (16 in IRIW), the others 0 or 1
(Granny's count): starting and stopping. The 90% share is dropped: the
bound implies more than 99.9% here, and the share is what failed.
MEASURED, with the mutants in a scratch copy (`git archive` of the
branch), load 2.6 to 3.5. The new code names only the first hart over
the bound, so the last column is that hart's share alone; another
hart of the same run may have fallen below 90%:

| mutant | new bound, 3 runs each | the 90% share of the hart reported, same runs |
|---|---|---|
| J1 `Lower::FENCE` false | every case and twin fails, 45 of 45, 3 of 3 | at 90.1 to 91.9% in IRIW's case and twin and WRC's twin in every run, WRC's case in 2; whether the run would pass is not known from these runs. At 512ab42 (the old guard, run 3 above) IRIW's case did pass, at 90.2% |
| J5 `lt` not compiled (refused in the JIT's gather) | CoRR, a word then a tryte of it, fails, 1,600,001 interpreted, 3 of 3 | passes, at 91.6 to 93.0% |
| J6 `tfill` not compiled | tfill beside an st fails, 1,600,008 interpreted, 3 of 3 | fails too, at 87.4 to 88.1% |
| `use_jit(1)` removed (one run, load 5.2) | every case and twin fails, all instructions interpreted | fails |

**Twins on this host** (MEASURED, 3 runs, load 2.7, 5.3, 10.0 with
Syncthing using about a core, the table 8.33 to 8.38 s), against the
Port twins of PR B:

| case | guest twin | Port twin (PR B) |
|---|---|---|
| SB+fence w,r+fence w,r | 42,115; 39,633; 44,498 | 12,394; 902; 13,609 |
| SB+lr.rl+fence w,r | 0; 0; 0 | 58,234; 21,944; 31,125 |
| SB+amoswap.aqrl+fence w,r | 60,001; 55,613; 56,194 | 28,479; 34,143; 47,804 |
| SB+amoadd.aqrl z between+fence w,r | 60,738; 66,891; 60,624 | 53,043; 59,428; 30,679 |
| MP+amoswap.rl+amo.aq | 13,216; 7,979; 9,484 | 2,595; 2,145; 10,881 |
| 2+2W+fence w,w+fence w,w | 4; 24; 5 | 0; 0; 0 |
| R+fence w,w+fence w,r | 4,449; 5,069; 3,563 | 0; 9; 0 |
| lr/sc increments | 124,901; 121,739; 115,269 | 196,693 to 199,421 |
| amoadd increments | 130,931; 110,956; 100,935 | 197,512 to 199,548 |
| tfill beside an st | 97,557; 96,494; 107,589 | 155,578 to 164,587 |
| MP (fences, address dependency, sc.rl, lr.aq), LB (all three), IRIW, WRC, S | 0 in every run | 0 |

- **2+2W's twin shows, a first:** it never showed at the Port on this
  core, nor on CI's runners (PR E). R's shows in every run.
- **SB+lr.rl's twin cannot show compiled.** The case's `Reserve` of Y
  goes to the next hart, hart -1, which then stores to Y in the shape:
  a store to a word it reserved itself. A compiled store that clears an
  epoch ends its run and calls `cleared` (port.rs), so a run boundary,
  the thread loop and the barrier in `cleared` sit between that store
  and the hart's next load, and the window closes (REASONED from the
  lowering, TRACED in PR 4). The case stays validated at the Port (P4).

**Mutants** (MEASURED, each applied in the PR worktree, rebuilt, the
guest table run 3 times, then restored and checked against HEAD; load
2.2 to 6.8 over the matrix, Syncthing using about a core. Since
Granny's review mutants go in a scratch copy, as an interrupted run
would have left one in the tree. The J1 row is the first guard's; the
bound's is above.) The Port column is
stage 4's matrix (PR B), except the P1 variant's, measured here. J
mutants change only compiled code, which the Port table never runs.

| mutant | guest table, forbidden per run | Port table (PR B) |
|---|---|---|
| P1 `fence(SeqCst)` emptied in `Port::fence` | SB+fences 3 of 3 (37,215; 40,630; 36,176); SB+amoadd between 1 of 3 (6); SB+amoswap 1 of 3 (2) | SB+fences 3 of 3 (4,538 to 10,418); SB+amoadd between 2 of 3; SB+amoswap 1; R 1 |
| P1 variant: the arm removed, `fence w, r` falls to an Acquire fence | none, 3 runs | none, 2 runs (here, load 2.4) |
| P2 Release arm removed | none | none |
| P3 Acquire arm removed | none | none |
| P4 the `lr` barrier removed | none | SB+lr 3 of 3 (37,004 to 39,657) |
| K1 AMO compare-and-swap Relaxed | 3 of 3, but 1 to 5 tries a run, a different case each time | SB+amoadd between 3 of 3 (1,618 to 2,819); MP+amos 3 of 3 (329 to 904) |
| K2 `sc` compare-and-swap Relaxed | none | none |
| A2 `sc` a load, compare, store | lr/sc increments 3 of 3 (24,094; 28,582; 32,347) | lr/sc increments 2 of 2 |
| J1 `Lower::FENCE` false (a fence ends the block) | by the first, 90% guard: every case in 2 runs; in the third IRIW passed, its twin failing | n/a |
| J2 the compiled fence helper does nothing | 3 of 3: SB+fences 138,699 to 142,699; R 69,676 to 84,819; 2+2W 8,892 to 14,285; MP+fences 535 to 9,172; S 4 to 8; SB+amoswap 498 to 640; SB+amoadd between 3 to 677 | n/a |

- **Which P1 stage 4 meant.** The two readings part. The emptied
  `fence(SeqCst)` matches Sherlock's probe (35,726 to 41,838) and these
  counts. Falling through to Acquire (`dmb ishld`) failed neither runner
  on this core. The emptied form at the Port, 2 runs here, gave
  SB+fences 4 and 8 (load 2.3), far fewer than stage 4's, so the guest
  table is now the stronger check on this core. `Port::fence` is
  unchanged since #114 began, so stage 4's P1 can only be a build with
  no barrier for `fence w, r`. That the Acquire form holds is odd: the
  architecture lets `dmb ishld` pass an earlier store to a later load,
  and the twins (no fence) show 40,000 a run. This core appears to
  order it anyway (REASONED from 0 in 5 runs). Nothing should rely on
  that.
- **K1 is weak evidence.** 1 to 5 tries in 200,000, in a case that
  changes from run to run, mostly cases with no AMO of their own. The
  likely cause is the harness: its meets are AMOs, and a Relaxed AMO no
  longer releases each hart's reset and results to the others
  (REASONED). The Port table catches K1 cleanly and remains the check
  for it.
- **What the guest table cannot see, and why** (REASONED unless
  marked). The Port table, with Miri, still carries these:
  - P2: it weakens `fence w, w` and `fence r, w`, which order the MP
    writer, LB, 2+2W, S and R. Their twins are 0 here, or 2+2W's 4 to
    24 in 200,000, too rare for a mutant to show in 3 runs. Miri catches
    P2 (PR E).
  - P3: it weakens `fence r, r`, the reader side of MP, IRIW and WRC,
    and the meets' `fence r, rw`. No load-to-load reordering has shown
    on this core, at the Port or compiled. Miri catches P3.
  - P4: only SB+lr.rl uses the `lr` barrier, and its twin cannot show
    compiled (above). The Port catches P4.
  - K2: only MP+sc.rl's reader would see it, a reader-side shape that is
    0 here, as at the Port. Miri catches K2.
- **J2 is the guest table's own catch**: a compiled `fence` that orders
  nothing fails SB, R, 2+2W, MP and S. No Port case runs the JIT's
  fence. J2 empties every compiled fence at once, the meets' `fence r,
  rw` included, which may add to the MP and S counts (REASONED). So it
  shows that losing them all is caught, not that each fence is: P2 and
  P3, each one kind of fence, pass.
- A1 is left out of the matrix: it breaks every meet, so each case is
  given up (above). A3, A4 and J3, the tryte store and run mutants,
  were not run.

**Validated by the guest table on this host:** SB+fences (P1, J2),
R (J2), 2+2W (J2), MP+fences (J2), S (J2, weakly), SB+amoswap and
SB+amoadd between (J2; P1 weakly), lr/sc increments (A2), and every
case's compiled run (J1, J5, J6, the interpreted bound). MP+amos, amoadd increments and
tfill beside an st have twins that show, but no mutant of theirs was
run here.

**x86-64 (REASONED).** TSO allows only a store's passing a later load.
The compiled store and load are adjacent `mov`s, so the SB-shaped
twins and R's should show there. P1 should fail, as `fence w, r` is
then an `mfence`. MP, LB, IRIW, WRC, 2+2W and S cannot show under TSO.
The Port's SB twins were 0 on CI's x86 runner (PR E), so the first CI
run of this PR is the first x86 evidence either way.

**CI.** No workflow change beyond a comment. ci.yml's "Test parallel,
release" step already runs the crate's lib tests with `--show-output`,
and miri.yml's run of the crate skips the module. libtest runs tests
on threads at once, so the Port table and the guest table first ran
together, sharing the cores: in two such runs the guest SB twin was
13,130 and 18,434, against 39,633 to 44,498 alone, which would have
confounded the first x86 figures. Both table tests now hold one mutex
(`LITMUS`), so each runs alone. MEASURED, the whole step, interleaved
with a build without the mutex, 3 pairs, load 3.4 to 5.4:

| | step | guest SB twin | guest SB+amoswap twin |
|---|---|---|---|
| one table at a time | 11.92, 12.80, 12.59 s | 36,689; 40,701; 35,253 | 54,653; 42,831; 37,499 |
| both at once | 11.02, 11.88, 11.36 s | 8,209; 28,949; 18,051 | 20,305; 27,221; 25,558 |

Run together, the guest SB twin came out about half as often: 18,403
a run on average, against 37,548. The Port's own SB twin ranged 122 to
1,049 with the mutex and 82 to 32,309 without. Without the guest
table the step's tests took 3.00 and 4.72 s, so it adds about 8 s here.
A 4-vCPU runner should take 10 to 30 s more (REASONED; IRIW's four
harts are the slow case where cores are short). The 15-minute step
timeout stays.

**Gates** (MEASURED). Before Granny's review, load 1.4 to 5.5: fmt and
clippy (`--workspace --all-targets -D warnings`) pass. The workspace
tests: 991 passed, 2 ignored. The release parallel tests: 71 passed.
wasm32 builds, actionlint passes, and `rust/jit/tests/clif` is
unchanged. Miri (nightly 2026-12-12): miri-fast's five steps pass
under Stacked and Tree Borrows. Rounds are unchanged on trylobite
9a1d1df: boot 850,387 steps and the benchmark 162,320,961, tryte and
packed, with the JIT and without, the output the same in all four.
After it the changes are to tests and docs only: fmt, clippy and the
workspace tests (991 passed) again, and miri.yml's step, the crate's
whole lib under Stacked Borrows with the mutex, passes, 10 tests in
623 s. Rounds run no changed code, so they were not run again.

### 2026-12-17 · Parallel mode under load: httpd and the benchmark (#114, stage 5, PR 5)

The load measurements the PR 5 survey asked for: trylobite's httpd
under concurrent clients, and the benchmark, in rounds and under
`--threads`, with the JIT and without. Labels: **MEASURED**,
**TRACED**, **REASONED**.

**Setup** (MEASURED unless marked).
- detrytus built from c175b92, since rewritten as f40a3fc (REASONED:
  the build worktrees are gone, so the commit cannot be checked
  again). What supports it: the binary prints per-hart `compiled` in
  `--stats`, which first came in 779ad64, and no runtime code changed
  from 779ad64 to f40a3fc (TRACED); c175b92 and f40a3fc differ in
  CONTEXT.md only (TRACED). The control is a
  second build of the same commit from another path and target
  directory.
- trylobite 8b61340 (60ea6ba, the pin to 25ccdf1, plus the load tools:
  `tools/httpbench.py` and `tools/benchmark.py` under `--threads`),
  disk built with `TRYFS_TIME=1767225600`, httpd and dhcp running,
  httpd's `recheck` at 86,400.
- httpbench: seed 20261217, 7 rounds, the configurations in a random
  order each round, 3 s to settle and a 3 s warm-up ending at a gate,
  so no request spans the boundary. Three workloads per run: small
  (`/small.html`, 8 clients, 10 s), big1 (`/big.bin`, about 1.5 MB, 1
  client, 5 s) and big4 (`/big.bin`, 4 clients, 5 s).
- Configurations: r = rounds with the JIT, rn = rounds `--no-jit`, t =
  threads with the JIT, tn = threads `--no-jit`, tl = threads with the
  JIT and `--device-latency none`; the digit is `--harts`. The
  baseline is r1.
- Host: this MacBook Neo, 2 performance and 4 efficiency cores; load
  average at each run's start 1.2 to 7.1, median 2.2.
- A ratio is the configuration's requests a second over r1's in the
  same round, the median over the 7 rounds.

**Clean** (MEASURED). 336 workload runs (16 configurations, 3
workloads, 7 rounds) from 112 detrytus runs, one a configuration a
round serving all three workloads; every one exit 0. None wedged, failed or exited early. No
request errored after the warm-up and gate, of any kind, so the
`closed, reused` errors seen while the tools were built did not come
up here.

**Resolution** (MEASURED). The control against r1, each round: small
0.93 to 1.00 (median 0.97), big1 0.97 to 1.09 (1.01), big4 0.98 to
1.09 (1.03). So differences under about 10% are not resolved by this
matrix.

| config | small | big1 | big4 | small p50 ms | big4 p50 ms | run CPU s | cores |
|---|---|---|---|---|---|---|---|
| r1 | 1.00 (249.9 req/s) | 1.00 (7.88 MB/s) | 1.00 (7.70 MB/s) | 31.7 | 764.5 | 26.1 | 0.88 |
| control | 0.97 | 1.01 | 1.03 | 32.5 | 742.5 | 26.0 | 0.88 |
| r3 | 0.52 | 0.43 | 0.55 | 61.1 | 1,376.4 | 27.0 | 0.89 |
| r6 | 0.43 | 0.35 | 0.49 | 74.1 | 1,570.7 | 27.8 | 0.89 |
| rn1 | 0.75 | 0.83 | 0.83 | 43.9 | 903.0 | 26.4 | 0.89 |
| rn3 | 0.49 | 0.41 | 0.51 | 65.2 | 1,483.2 | 27.4 | 0.89 |
| rn6 | 0.40 | 0.33 | 0.45 | 78.7 | 1,688.3 | 27.0 | 0.89 |
| t1 | 0.63 | 0.09 | 0.10 | 51.5 | 7,379.5 | 14.3 | 0.42 |
| t3 | 0.94 | 0.09 | 0.10 | 33.2 | 7,555.7 | 19.1 | 0.56 |
| t6 | 0.93 | 0.09 | 0.10 | 33.1 | 7,699.1 | 19.9 | 0.58 |
| tn1 | 0.52 | 0.09 | 0.10 | 62.4 | 7,904.2 | 15.9 | 0.46 |
| tn3 | 0.83 | 0.09 | 0.10 | 38.8 | 7,971.8 | 20.6 | 0.60 |
| tn6 | 0.83 | 0.09 | 0.10 | 38.3 | 8,025.6 | 21.4 | 0.62 |
| tl1 | 4.01 | 2.68 | 3.23 | 8.2 | 232.7 | 26.6 | 0.91 |
| tl3 | 3.42 | 2.30 | 2.85 | 8.3 | 258.1 | 41.7 | 1.42 |
| tl6 | 2.48 | 2.04 | 2.54 | 12.3 | 285.6 | 44.0 | 1.50 |

"Run CPU s" and "cores" (CPU time over wall time) are per run, and a
run serves boot, warm-up and all three workloads, so they are not a
workload's own. p99s are in the matrix's summary (matrix.txt).

Each round's ratio, lowest to highest (MEASURED, from the matrix's
per-run records):

| config | small | big1 | big4 |
|---|---|---|---|
| control | 0.93 to 1.00 | 0.97 to 1.09 | 0.98 to 1.09 |
| r3 | 0.50 to 0.57 | 0.41 to 0.44 | 0.52 to 0.56 |
| r6 | 0.39 to 0.46 | 0.34 to 0.37 | 0.45 to 0.50 |
| rn1 | 0.71 to 0.77 | 0.81 to 0.84 | 0.81 to 0.89 |
| rn3 | 0.48 to 0.52 | 0.39 to 0.42 | 0.49 to 0.53 |
| rn6 | 0.39 to 0.44 | 0.33 to 0.35 | 0.44 to 0.46 |
| t1 | 0.60 to 0.71 | 0.09 to 0.10 | 0.10 to 0.11 |
| t3 | 0.92 to 1.01 | 0.09 to 0.10 | 0.10 to 0.10 |
| t6 | 0.92 to 1.01 | 0.09 to 0.10 | 0.09 to 0.11 |
| tn1 | 0.50 to 0.56 | 0.09 to 0.10 | 0.09 to 0.10 |
| tn3 | 0.77 to 0.88 | 0.09 to 0.10 | 0.09 to 0.10 |
| tn6 | 0.82 to 0.89 | 0.09 to 0.10 | 0.09 to 0.10 |
| tl1 | 3.89 to 4.36 | 2.60 to 2.88 | 3.06 to 3.41 |
| tl3 | 3.26 to 3.79 | 2.21 to 2.37 | 2.72 to 3.01 |
| tl6 | 2.02 to 2.69 | 1.92 to 2.14 | 2.49 to 2.83 |

**What it shows.**
- **Rounds slows as harts are added** (MEASURED): small 0.52 at 3
  harts and 0.43 at 6, big1 0.43 and 0.35, big4 0.55 and 0.49, at the
  same 0.89 cores. Rounds runs every hart on one thread, so the added
  harts share it (REASONED). Without the JIT, rn1 is 0.75 (small) and
  0.83 (big1, big4).
- **Threads at the default device latency** (MEASURED): small 0.63,
  0.94 and 0.93 at 1, 3 and 6 harts; without the JIT 0.52, 0.83 and
  0.83. big1 and big4 collapse to 0.09 to 0.10 at every hart count,
  with or without the JIT: a big1 request takes about 2 s (p50 2,039 to
  2,111 ms against r1's 186), so each run completed 3 big1 requests,
  or 4 big4 requests (one a client). Requests in flight at the end of
  the 5 s window are let finish, so those runs' wall ran past it: 5.76
  to 6.38 s for big1 and 7.36 to 8.08 s for big4. The rates are
  quantised, and the ratio says only that it is about a tenth.
- **Why the big transfers collapse** (REASONED, not isolated here):
  parallel mode charges the network device's stated latency in host
  microseconds, and the device thread looks at the link every 1 ms
  (detrytus #192, open). A big transfer is many sends, each paying
  that, while small replies are few. The tl rows are consistent with
  it (the collapse goes and the threads run 2 to 4 times r1), but tl
  changes two things at once, so this matrix does not isolate the
  cause.
- **tl is not like-for-like with r1.** `--device-latency none` changes
  the device model as well as the runner, so the tl ratios are not the
  speed of threads against rounds. They show what threads reach with
  device pacing removed: small 4.01, 3.42 and 2.48 at 1, 3 and 6 harts,
  big1 2.68, 2.30 and 2.04, big4 3.23, 2.85 and 2.54, using 0.91, 1.42
  and 1.50 cores across the run (MEASURED).
- **6 harts on this host** (Eelco's direction): only 2 cores are
  performance cores, so 6 harts' figures say nothing about scaling,
  under threads or rounds. They are to be measured again on a larger
  host. 3 harts also exceed the performance cores, so the same caution
  applies there, less sharply (REASONED).

**The benchmark** (MEASURED, trylobite's `tools/benchmark.py` on the
same disk, `rsort < words | tee sorted | rsort -r -u | wc`;
3 runs each, the configurations interleaved, load 1.9 to 2.4; every
run exit 0 with the same output). Which binary it ran is not recorded:
the script sets no `DETRYTUS`. It was this branch's runtime code
(REASONED): every threads row prints `compiled`, which no build before
779ad64 prints, and no runtime code changed from 779ad64 to f40a3fc.
Wall time as benchmark.py reports
it, then detrytus' own (`--stats`):

| config | wall | detrytus wall | instructions | compiled |
|---|---|---|---|---|
| rounds, JIT | 3.0 to 3.3 s | n/a | 153,276,289 steps | n/a |
| rounds, `--no-jit` | 4.6 to 4.9 s | n/a | 153,276,289 steps | n/a |
| threads, JIT, 1 hart | 4.0 s | 3.641 to 3.651 s | 121.5 M | 78% |
| threads, JIT, 3 harts | 4.2 to 4.3 s | 3.897 to 3.954 s | 133.8 to 134.0 M | 59 to 60% |
| threads, JIT, 6 harts | 4.3 to 4.4 s | 3.916 to 4.007 s | 135.5 to 136.2 M | 57 to 58% |
| threads, `--no-jit`, 1 hart | 4.6 to 4.7 s | 4.274 to 4.298 s | 121.6 M | 0 |
| threads, `--no-jit`, 3 harts | 4.5 s | 4.121 to 4.171 s | 133.3 to 134.0 M | 0 |
| threads, `--no-jit`, 6 harts | 4.5 to 4.6 s | 4.138 to 4.216 s | 133.3 to 133.9 M | 0 |

- Rounds counts steps and threads instructions retired, so those
  columns do not compare across the two (TRACED: platform.md, the
  `--stats` line). The step count differs from the rounds gate's
  162,320,961, likely because the guest code is trylobite 60ea6ba's,
  not 9a1d1df's (REASONED, not traced; 8b61340 adds to 60ea6ba only
  the two tools, their tests, docs, a .gitignore line and an
  `httpbench` make target).
- The per-hart counts, now in `--stats`, show where the work went. At
  6 harts, harts -3 and -2 carry about 70 M compiled between them (30.5
  to 31.1 M and 38.6 to 38.9 M), harts 1 and 2 compile almost nothing
  (0 to 3,560), and harts -1 and 0 fall between (0.4 to 8.7 M). At 3
  harts the split moves from run to run: hart -1 compiled 29.3, 29.6
  and 50.0 M. Which hart runs a process is the guest scheduler's
  choice, so the split is not a property of the build (REASONED).
- Threads with the JIT took longer than rounds with it on this
  benchmark, and the JIT gains less under threads: its wall is 0.85 to
  0.87 of `--no-jit`'s at 1 hart, 0.93 to 0.98 at 3 and 6, against
  0.61 to 0.72 in rounds (from the wall column, rounded to 0.1 s).

### 2026-12-17 · The console's output is taken, not kept (#194)

- `run` in rounds mode rebuilt the whole console output as a String each
  pass to print its tail, so an idle `--live --net` run (about 1,000
  passes a second) slowed with everything the guest had written.
- It now takes the new output each pass (`Console::take_text`, as
  threads mode and the wasm module already did), so a pass costs what
  was printed in it and the buffer holds nothing between passes.
  Each `u32` is one character, so no pass splits one and the bytes
  written are the same.
- Readers checked: the debugger keeps its own `printed` index into
  `console.output` and does not run through this loop; `Console::text`
  stays for the tests that read a run's whole console after it ends,
  each on its own machine (conformance, lockstep, parallel's guests and
  jit tests, jit's same.rs, tc's program and library tests, tryst's
  tests through run.rs and their shared common helpers); nothing in
  `run` reads the history after the loop. Pinned by
  `a_pass_leaves_no_console_history` and
  `passes_print_what_the_whole_history_would` in main.rs.

### 2026-12-17 · Parallel mode looks at the link as a send finishes; links can announce frames (#192, PR 1)

The first of three PRs Eelco approved for #192, from its survey: this
one; then the user and UDP links on an I/O thread that waits in
`poll(2)` and announces its frames (PR 2); then the device latency
under threads (PR 3). Labels: **MEASURED**, **TRACED**, **REASONED**.

**The problem** (TRACED at 610e8a8). In parallel mode the device
thread looked at the link every `POLL_ROUNDS` (1,000) microseconds,
whatever `--device-latency` said, and only then. So a loopback round
trip waited for the next look even under `none`, and so would every
frame a link makes in reply as it takes one (the user link's ACKs,
ARP and DHCP answers), while a link with nothing to say still woke the
device thread 1,000 times a second.

**What changed.**
- **The core** (rust/core/src/net.rs): `Link::wake_with(ready) -> bool`,
  defaulting to false, and `Ready`, an `Arc<dyn Fn() + Send + Sync>`. A
  machine that can be told asks once before a run; a link that answers
  true calls `ready` whenever a frame comes that `receive` would
  return, and only once `receive` would find it. A frame that comes
  during `send`, or waits before the link is asked, needs no call:
  the machine looks after every send and once at the start. Calls
  coalesce, so one per batch is enough, and `wake_with` runs under the
  devices lock, so it must not wait for the machine (its rustdoc says
  all of this). `Loopback` answers true and never calls it: its frames
  come only during `send`. Rounds mode never asks and keeps its look
  every 1,000 rounds.
- **Parallel** (rust/parallel/src/lib.rs). `run_with` asks the link
  (`Shared::listen`) under the lock, once the device thread exists and
  before it first takes the lock. `ready` sets `Shared::link_ready`,
  then unparks the device thread. `Devices::advance` looks at the link
  when the flag was set (taken by whoever catches up first, under the
  lock), when a send finishes in that advance, and, only for a link
  that does not announce, when `next_poll` has passed. `next_event`
  leaves out the scheduled look for a link that announces.
- **The look at the start.** `listen` sets the flag once the link
  answers true, so the first catch-up looks for frames that waited
  before the link had a `ready` to call. Without it such a frame
  waited for the next announcement or send (Granny's review, TRACED).
- **A panic in `wake_with`** is caught in `listen` and ends the run with
  `Ended::Host`, recorded under the lock `listen` holds: it runs
  outside every thread's `guarded`, and `guarded` would take the lock
  again (Granny's review).
- **No announcement is lost** (REASONED). The flag is stored before the
  unpark; the device thread reads it under the lock after its park
  returns, and an unpark made before it parks leaves a token, so its
  next park returns at once. A hart that catches up first takes the
  flag and looks itself; the device thread then finds nothing to do.

**Decisions.**
- **The look after a send is for every link**, not only those that
  announce. It is what hands a loopback frame back at once, and today's
  `--net user` link makes its replies inside `send` and flushes the
  guest's data to the host only in a look (survey 1.3). The cost: the
  user link's whole `poll` (a syscall or more per flow) runs under the
  devices lock on every send, not once a millisecond. Miles's httpd
  matrix (Measurement, below) resolved no cost from it. PR 2 moves that work to the I/O thread, where `receive`
  becomes a pop.
- **The waker holds its own `Arc<AtomicBool>` and the device thread's
  handle, not the `Shared`.** The link lives in the bus, inside
  `Shared`, so a waker holding `Shared` would be a cycle that never
  frees the RAM; and `Parallel::bus()` after a run needs
  `Arc::get_mut`, which fails while any other `Arc` or `Weak` to it
  lives (TRACED).
- **A send's look does not move `next_poll`**: a link that does not
  announce is still looked at at least every 1,000 microseconds,
  however many sends come between (REASONED: simplest, and the
  schedule stays one rule).
- **Not done**: the survey's loopback ping-pong guest bounded in wall
  time. The unit test below pins the look after a send for one
  catch-up only; the ping-pong would also have pinned the round trip's
  latency end to end, through the device thread's wakes. A wall-time
  bound on that would be flaky on this host, whose timed park
  overshoots by up to 1.8 ms (MEASURED in #114 stage 3).

**Tests.** Each new test was seen to fail before the parallel change
and pass after it (MEASURED, interpreted and compiled).
- rust/parallel/src/tests.rs,
  `a_send_that_finishes_is_followed_by_a_look_at_the_link`: the loopback
  link, a buffer armed, a send ending at 5 µs with the next scheduled
  look after it; one catch-up to 5 µs must end the send and fill the
  buffer. Before: "the frame came back into the buffer" failed.
- rust/parallel/tests/guests.rs,
  `the_device_thread_looks_at_a_link_when_it_announces_a_frame_for_a_hart_in_wfi`:
  hart 0 arms a buffer and sleeps in `wfi`; the link's frame comes 5 ms
  later and the test calls `ready`. The link counts the looks made
  before its frame came, which must be exactly one, the look at the
  start. Before: 7 (interpreted) and 42 (compiled) looks; 15 of 15
  runs give 1 after. Two mutants of the change hang it to the
  20 s bound: `ready` without its unpark, and a catch-up that ignores
  the flag.
- The old outside-link test is now
  `the_device_thread_looks_at_a_link_that_does_not_announce_for_a_hart_in_wfi`,
  the same program through a shared helper: the scheduled look stays
  pinned for links that do not announce (`--net user` and `udp:`
  until PR 2).
- From Granny's review, in rust/parallel/src/tests.rs:
  - `a_frame_waiting_before_the_link_is_asked_to_announce_is_looked_at`
    (hers): failed at fd4178d, "the frame that waited came into the
    buffer"; passes with the look at the start.
  - `an_idle_machine_with_an_announcing_link_plans_no_wake` (hers):
    passed at fd4178d, and fails (`next_event` 0, not `i64::MAX`) with
    `!self.announces` dropped from `next_event`, the mutant under which
    the device thread spins and every other test passed.
  - `a_link_that_panics_when_asked_to_announce_ends_the_run`: failed
    before the fix with "the run ended in time: Disconnected" (the
    panic escaped `run_with`); now the run ends with its message.
- `the_device_thread_finishes_a_send_and_looks_at_the_link_for_a_hart_in_wfi`
  lost its 2 ms wait, which only set up a scheduled look that a
  loopback link no longer gets.

**Gates** (MEASURED on 5eab344, the PR's last code and docs, each by
its own exit status; this Mac, stable 1.100.1, nightly 2026-12-12 for
Miri):
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`:
  clean.
- `cargo test`: 997 passed, 0 failed, 2 ignored.
- `cargo test --release -p detrytus-parallel`: the lib's 22 passed
  (`--lib --show-output`, as CI runs it); with `--tests`, the lib's
  22, the 50 guest tests and the 5 JIT tests passed.
- The wasm32 release build: built.
- `cargo miri test -p detrytus-parallel --lib`: 14 passed, 652 s. The review's
  unit tests take Miri through `listen`; no Miri test calls `ready`
  from another thread.

**Measurement** (MEASURED by Miles, release builds of fd4178d, the
PR's first fix, against base 610e8a8; the review's later commits
change only `listen` and the docs; trylobite a90b422 with
`TRYFS_TIME=1767225600`; this Mac, other work running):
- **Rounds step counts**: boot 1,375,950 steps and `make benchmark`
  153,383,292, identical on base and branch with the same output. No
  rounds code changed (TRACED), and this confirms it. (These are
  a90b422's figures, not the 9a1d1df gate's.)
- **httpd** (trylobite's `tools/httpbench.py`, 5 interleaved rounds,
  seed 192; small, big1 and big4 under rounds1, t1, t3, t1n and t3n,
  where n is `--device-latency none`): branch over base, the median
  per-round ratio is 0.966 to 1.024 in all 15 cells, with 0 errors in
  150 runs, and the same cores used. The extra look after each send,
  under the lock, costs nothing this matrix could resolve.
- **No throughput change from PR 1 alone is expected** (REASONED):
  `--net user`, which httpbench uses, does not announce until PR 2, so
  it is still looked at every millisecond. PR 1 adds only the look
  after each send.
- **`closed, reused` under `--warmup 0` is unchanged** (trylobite #317):
  t1 small, 3 interleaved rounds, seed 317, 14 such errors on base
  against 13 on the branch.

**For PR 2** (REASONED).
- `wake_with` is called once, in `run_with`, under the devices lock,
  after the I/O thread may already be running. The front must keep
  `ready` where the I/O thread reads it, and must not wait for the
  machine there. It need not call `ready` for frames that already
  wait: the machine looks once at the start.
- That covers a frame the I/O thread queues while `wake_with` runs,
  having found no `ready` yet, only if the front keeps `ready` under
  the same lock as its queue (as the guest test's `Announced` keeps it
  under a `Mutex`). Then a frame queued without a `ready` to call is in
  the queue before `wake_with` returns, so before the look at the
  start. A separate lock for each could let the I/O thread find no
  `ready`, and queue the frame after that look (Granny's re-review).
- The I/O thread must call `ready` only after the frames are in the
  queue `receive` pops, or the look it brings may find nothing.
- `ready` coalesces: one flag, one look that drains every frame. One
  call per batch queued is enough; one per frame costs unparks.
- In parallel mode `may_receive` no longer matters for a link that
  announces; rounds mode still reads it for live pacing, so a front
  used there should keep answering true.
- `ready` never takes the lock, so it may be called from anywhere,
  inside `send` included.

### 2026-12-17 · The user and UDP links announce their frames: an I/O thread (#192, PR 2)

The second of #192's PRs, option (c) of its survey, which Eelco
approved. Labels: **MEASURED**, **TRACED**, **REASONED**.

**The problem** (TRACED at f1ccdef). PR 1 let a link announce its
frames (`Link::wake_with`), but `--net user` and `udp:` did not, so
parallel mode still looked at them every 1,000 microseconds, idle or
not. And the user link did its host-side work (reading sockets,
writing the machine's data to the host, sending again) only when the
machine looked, so data the machine sent reached the host at the next
look.

**What changed** (rust/cli/src/pump.rs, nat.rs, net.rs).
- **`Pumped<H>`**, one generic wrapper for both links. The link stays a
  synchronous `Link` behind a mutex. `send` is as before and then pokes
  the thread; `receive` pops the link's queue and, when it is empty,
  runs the same host-side pass as before, then pokes the thread too.
- **The thread starts in `wake_with`**, which answers true. Rounds mode
  never asks, so it has no thread and works the link as before.
- **Each loop:** under the lock, take every poke, then the pass, then
  `ready` if frames wait, then the poll set and the next deadline;
  poll(2) outside the lock. A poke after they are taken ends the wait
  at once, so none is lost. `ready` is called only after the pass has put
  frames where `receive` finds them, under the same lock.
- **`HostSide`**, the trait the thread drives: `interest`, `deadline`,
  `pass`, `waiting`, and `wake_by` for the link's own helper threads.
  The user link waits on its ping socket, each UDP port's socket and
  each forwarded port's listener for reading; on a connection for
  reading only while `step` would read it (`TcpFlow::reads`, the one
  place that decides it), for writing only while the machine's data
  waits; and leaves a connection with neither out. Its deadline is the
  first connection due to send again (`TcpFlow::unacknowledged` plus
  `rto`; a forwarded connection's SYN is due at once) or UDP port to
  close. The UDP link reads into a queue of at most 64 and waits on its
  socket while the queue has room.
- **Wakes** go through a `UnixDatagram` pair, made with the link:
  `send`, a `receive` that passed, the connect and lookup threads (which
  always poke: see the waker pair below), and
  `Drop`, which stops the thread and joins it, so the link's sockets
  close with it.
- **poll(2) is declared by hand**, as `socket` and `setsockopt` are:
  `nfds_t` is an unsigned long on Linux and an unsigned int on macOS,
  the BSDs and Android. No new dependency.
- **Lock order.** The machine's side holds the devices lock and then
  the link's; the thread holds the link's alone and calls `ready` under
  it. That is safe only because parallel mode's `ready` sets a flag and
  unparks a thread; a `ready` that took the devices lock would
  deadlock. `Pumped`'s rustdoc says so.
- **A failure on either side** poisons the link's lock, and the other
  side then panics too, which parallel mode records as the host's
  failure, rather than run on with a silent link. A poll(2) error other
  than EINTR panics under the lock for the same reason.

**Decisions.**
- **(c), not (a) or (b)** (survey). (a), the thread owning the link,
  makes `send` asynchronous and changes rounds mode; (b), poll only and
  call `ready`, breaks the contract (a readable socket is often no
  frame for this link) and spins on reads it holds back.
- **`receive` keeps its pass**, as approved, and then pokes the thread:
  a pass on the machine's side can take an event the thread's set was
  built for (an accept, a read) between the set being built and the
  wait, and leave work the thread does not know of (a SYN due now, a
  retransmission). REASONED; no test can make that race happen on
  demand, so this poke is the one wake no test pins (below). It costs
  a wake per look that ends empty; Eelco measures throughput.
- **The waker pair is made with the link, not with the thread**, so a
  helper thread started before the machine asked still has something
  to poke, with no lock and no ordering question. Pokes with no thread
  to take them wait in the pair's buffer until it fills, then are
  dropped: either way nothing waits on them, and a thread started later
  takes those that wait in its first pass. A link with no pair is a startup
  error (`--net: ...`), as a socket that cannot be opened is.
- **The thread's first pass is not needed** (REASONED, and a mutant
  without it passes every test): sockets are level-triggered and pokes
  wait, so a first wait would end at once for anything that came before
  the thread started. It stays, as the simplest order.
- **The UDP link's queue** of 64 keeps a machine that does not look from
  filling memory; the rest waits in the socket, which drops what it
  cannot hold, as a wire would.
- **Tests use a user link without its ping socket.** On macOS an ICMP
  datagram socket also gets ICMP meant for other sockets (MEASURED: a
  probe's ping socket read another socket's port unreachable), so the
  other tests woke every link's thread and hid a missing wake: three
  mutants passed every test until this changed. In use this means the
  user link's thread also wakes, and passes, for ICMP the host gets for
  others; it drains the socket, so that is a wake, not a spin. A raw
  ping socket (where the host allows no datagram one, so as root) gets
  every ICMP packet the host receives, and the thread wakes and passes
  for each: also a wake per packet, not a spin.
- **An accept that fails holds the forwarded ports off for 100 ms**
  (`ACCEPT_RETRY`; Granny's review). Out of descriptors, a Linux host
  leaves the connection in the listener's queue, so the listener stays
  readable and the thread would spin under the lock until a descriptor
  freed (REASONED for Linux; on macOS the connection is taken off the
  queue and closed). Until the retry time the listeners are out of the
  poll set and the deadline holds it. A connection reset before it was
  taken (ECONNABORTED) is gone from the queue and is not a failure.
- **Not done:** a ping test. A ping to a loopback address is answered
  from 127.0.0.1, which the link maps back to the gateway, so the reply
  does not match the ping it recorded (`pings` is keyed by the address
  pinged); only a ping to another host is answered, and a test cannot
  count on one. Unchanged by this PR.

**Tests** (rust/cli/src/nat.rs and net.rs, `tests::pumped`; helpers in
`pump::testing`). Real loopback sockets; waits are bounded (10 s) and
only end a hang. A test that triggers an event first waits until the
thread waits with nothing to do (`Pumped::idle`: under the lock, its
pokes taken and as many waits begun as passes made), so the event under
test is the only thing that can wake it.
- Announced with no look between, the first `receive` taking the frame
  from the queue: a forwarded connection's SYN (needs the deadline: the
  accept and the SYN are two passes), a host connect's SYN+ACK and a
  lookup's answer (each helper held back by a lock until the thread
  waits, so only its poke can wake it), a UDP answer, data from the
  host, a SYN+ACK sent again by the timer alone (`rto` 50 ms), and
  frames queued before the machine asked (user and UDP links).
- What the machine sends reaches the host with no `receive` (on today's
  code it waited for a look; nat.rs's older test calls `poll` by hand).
- No spin: an idle link, a connection held back (the host's data unread
  in the socket), the same connection hung up both ways, and a full UDP
  queue: at most one pass in 100 ms of quiet. The host hangs up with a
  reset (`SO_LINGER` 0): its FIN would wait behind the data the link
  holds back, in a shut window, and Linux reports a hang-up only once
  both ways are closed, so the first CI run on Linux never saw one
  (macOS reports it on the machine's end alone).
- Dropping the link stops and joins its thread: the forwarded port can
  be bound again.
- What waits in the link for the host (its socket full) reaches it as
  it reads, with no send and no receive: the thread waits for room to
  write (Granny's test).
- After an accept fails (forced with a UDP socket posing as a
  listener), the listeners are out of the poll set and the deadline
  holds the retry time. Granny's fd-limit test, which fills the
  descriptor table so a real connect cannot be accepted, is ignored (it
  lowers the process's limit) and is run alone.
- After the retry time a connection waiting in a listener is accepted,
  the hold is cleared and the listener is back in the poll set; before
  it, nothing is accepted (Granny's re-review). Without the clearing,
  which no other test needed, the deadline would stay in the past and
  the thread would spin with the forwards shut.
- End to end, in parallel mode, a UDP link (as guests.rs's test with
  `Announced`): the hart sleeps in `wfi`, the datagram comes 5 ms after
  the buffer is armed, and the link is looked at once before it, at the
  start.

**Seen to fail** (MEASURED, each test against mutants of the change,
two full rounds agreeing; a mutant is today's code or one rule broken):
- Today's code, the links not announcing: all 16 fail; the end to end
  test with "looked at 6 times before the frame came, not once".
- A link that says it announces but has no thread: 14 of 16 time out
  (the idle and drop tests pass: no thread, nothing to spin or stop).
- No deadline: the forwarded SYN and the timer's SYN+ACK time out.
- Helper threads that do not poke: the connect and lookup tests, and
  those that connect first, time out.
- `send` that does not wake the thread: 5 fail, among them what the
  machine sends to the host (the read times out) and the UDP answer.
- A held-back read waited on: 30,636 and 31,264 passes in 100 ms.
- A full UDP queue waited on: 82,242 passes.
- The UDP link's socket, the user link's UDP ports, or its listeners
  not waited on: the matching announce tests time out (the end to end
  test too, for the UDP link).
- Pokes never taken: the thread never waits idle; 9 fail.
- `Drop` that does not stop the thread: the drop test times out.
- POLLOUT never asked for: the host's read fails with WouldBlock after
  10 s (before Granny's test, every test passed with it).
- Today's `poll_forward` against the accept test: "the listener is left
  out" fails. Granny's fd-limit test, run alone, passes on macOS before
  and after the fix, as she expected; it is for Linux.
- Survivors, each REASONED: a held-back connection put in the set with
  no events (macOS reports nothing for it; Linux reports a hang-up
  whatever is asked, so it would spin there, where CI runs); `receive`
  without its poke (above); no first pass (above).

**Gates** (MEASURED on this branch's last code, each by its own exit
status; this Mac, stable 1.100.1):
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`:
  clean.
- `cargo test --workspace`: 1,017 passed, 0 failed, 3 ignored (after
  the review fixes; the third is the fd-limit test).
- `cargo test --release -p detrytus-parallel`: `--lib --show-output`,
  as CI runs it, 22 passed; in full, the lib's 22, the 50 guest tests
  and the 5 JIT tests passed.
- The wasm32 release build: built.
- The CLI's unit tests 20 times in a row, and 20 more with six busy
  processes competing for the cores: 40 of 40 passed. After the review
  fixes, the 18 thread tests 20 times in a row: 20 of 20 passed.
- Not run here: the Linux `nfds_t` branch is compiled only by CI; Miri
  does not run the CLI.
- After the re-review's test (4d6581c): `cargo test --workspace` 1,018
  passed, 0 failed, 3 ignored; the thread tests 10 times in a row, 10
  of 10 passed.

Measured (MEASURED, 4d6581c against f1ccdef, both release builds with
stable 1.100.1, on the 2P+4E laptop at load average 1.7 to 4.2):

- Idle CPU, detrytus-site's disk booted with `--live --net user
  --forward`, 60 s after a 40 s settle, two runs each: `--threads` 1.6
  and 1.5% of one core at f1ccdef, 0.1 and 0.1% here (the device
  thread now sleeps until the link announces). Rounds mode here: 2.1
  and 1.9%, its 1 ms look unchanged until PR 3.
- trylobite's `tools/httpbench.py`, 5 rounds, the f1ccdef build as the
  control of `threads1n` (`--threads --device-latency none`): control
  against this build 1.01 (`small`), 1.00 (`big1`), 1.02 (`big4`), so
  neutral at this host's speed, and no slower with the link's reads
  under its own lock. 0 errors in 60 runs. At the default latency,
  `threads1` still runs at 0.13 (`small`) and 0.03 (`big1`, `big4`) of
  `threads1n`: that cap is PR 4's.

### 2026-12-17 · A live rounds run sleeps until a frame, a key or a deadline (#192, PR 3)

The third of #192's four PRs, the rounds-mode extension of its survey,
which Eelco approved with the guest clock as option O3. Labels:
**MEASURED**, **TRACED**, **REASONED**.

**The problem** (TRACED at ea93dfd). PR 2's links announce their
frames, but only parallel mode asked them to. A live rounds run with a
link still moved the clock 1,000 ticks and then waited 1 ms
(`LIVE_NET_WAIT`), so that its look every `POLL_ROUNDS` found a frame
within about a millisecond: about 1,000 wakes a second while idle.
And the clock moved before the wait, so a key that cut the wait short
left the guest up to that slice ahead.

**What changed.**
- **The core** (machine.rs, bus.rs, net.rs). `Machine::set_real_time`,
  next to `set_pace`: when every hart waits for a timer compare, a
  `wrs` deadline, a hot-plug change or the link's next look, the clock
  does not move; the machine records what it waits for
  (`Machine::idle`: `Idle::Until(t)`, or `Idle::Outside` when only a
  frame the link announces, or a key, can come) and the chunk ends.
  `pass_idle(ticks)` then moves the clock on by the real time the
  caller waited, never past `t`. The machine's own work (a block
  command, a send) is still skipped to at once, as #103 decided.
- **`Bus::listen(ready)`** asks the link (`Link::wake_with`) and
  records whether it announces. For one that does, `net_wake` plans no
  look; `look_at_link` makes the next round look whatever its number
  (`net_wake` is then now, and `next_event` now + 1); and `advance`
  looks in the first round and in each round a send finishes in, which
  `wake_with`'s contract asks of every machine that asks (a frame
  waiting before it asked, or made during a send, brings no call).
  Running, the look every `POLL_ROUNDS` stays.
- **The CLI** (live.rs, main.rs). The live console's threads and the
  link now hand over on one channel (`Message`: bytes, end, size,
  link). `Live::ready` sends `Link`, coalesced by an `AtomicBool`
  cleared when a wait takes it, before the machine looks, so a frame
  after the look sends again. A live rounds run calls
  `set_real_time(true)` instead of `set_pace`, and `listen` once the
  link is attached. Between chunks `live::turn` waits: until
  `Idle::Until(t)`, `t - now` microseconds; for `Idle::Outside`, until
  something comes; for a stall, up to `LIVE_WAIT` (20 ms) for a key, as
  before; running, not at all. Then `pass_idle` with the time waited,
  and a look at the link if it announced. `LIVE_NET_WAIT` is gone.

**The guest clock, O3** (Eelco's choice from the survey). Wait first,
then advance by the host time that passed, capped at what the harts
wait for; a frame or a key after `e` microseconds moves `time` by `e`
ticks, plus the round that looks. A timer waited for is never early
in real time by more than a tick per wake (Granny's review: each idle round counts
one tick nobody waited for, so 10,000 wakes before it make it 10 ms
early at most), and is late only by the host's wake latency. One
exception, from the regression fix below: what falls due while the
machine's own work is in flight (a block command, a send) is not waited
for, so its clock runs ahead of real time then. The real-time and
monotonic clock registers read the host and are not affected.

**Superseded.**
- **2026-11-23, "A live console paces idle time"**: the live command no
  longer paces idle skips (20,000 ticks every 20 ms); it waits for what
  the harts wait for in one wait, measured. "Only idle time is paced"
  and "a run with `--input` still skips at once and stays
  deterministic" still hold, with "paced" read as "waited for in real
  time". The web page (`rust/wasm`) still paces through `set_pace`.
- **#103, "A millisecond wait with a network link"** (`LIVE_NET_WAIT`):
  removed. A link that announces is not looked at on a schedule while
  idle; one that does not (its thread could not start, or not on unix)
  is waited for until its next look, `Idle::Until`, which keeps the
  millisecond. #103's "the link's looks (every `POLL_ROUNDS`) ... take
  real time" now holds only for a link that does not announce.
- **#192 PR 1, "Rounds mode never asks and keeps its look every 1,000
  rounds"**, and PR 2's "rounds mode never asks, so it has no
  thread": a live rounds run asks now, so the link's I/O thread runs
  there too. A run that is not live never asks, and is unchanged.

**Decisions.**
- **The terminal's size goes through the same channel**, rather than
  capping the wait at `SIZE_EVERY`: a cap would wake an idle machine
  twice a second. The size thread sends only on a change; that ends a
  wait, the machine goes idle again, and the clock has moved only by
  the time that passed.
- **Every announcement brings a look, idle or running.** The flag is
  cleared when the wait takes the message, and the link's thread
  announces again only when it next wakes, so a frame left in the link
  would wait for the next look on the schedule, or forever while idle.
- **`net_wake` is now while a look is due**, so the round that looks is
  not taken for idle again before it runs (REASONED: without it the
  told round would end its chunk idle with a frame on its way in; the
  mutant fails the announce test).
- **After `pass_idle` reaches what the harts waited for, the next round
  does not skip** (`Machine::passed`). Found by the first test: at a
  `wrs` deadline the skip drops the deadline as reached, sees nothing
  to wait for and takes the stall path, which wakes the harts and would
  cost the console's 20 ms wait (MEASURED: the test ran to a stall,
  `StepLimit`, before this).
- **The no-link idle loop is unchanged**, as the brief scoped it:
  `Idle::Outside` needs a link that announces and may bring a frame
  (`may_receive`); otherwise nothing to wait for is still a stall,
  which wakes every hart and waits up to 20 ms for a key. That covers
  an empty `--net loop` too, which waited 1 ms before and waits 20 now.
- **Each wake costs a round**: the round that found every hart waiting
  moves `time` by one, as every round does. A wait that runs to its
  end lands exactly where an unpaced skip would; one cut short by a key
  or a frame costs a tick more than the time waited.
- **Plain fields, no atomics, in the core**, so Miri has nothing new to
  check; the one atomic is in the CLI.

**Tests.** Each was watched fail before the code that makes it pass,
in stages: inert stubs of the new API first, then the real-time skip,
then `pass_idle`, then the looks (MEASURED).
- rust/cli/tests/pace.rs, on both RAM layouts:
  - `in_real_time_the_clock_waits_for_the_caller_while_every_hart_waits`:
    on the stubs `idle` was None (the skip jumped); with the skip, the
    clock stayed at 7 where 100,003 was due; with `pass_idle`, the run
    stalled at the deadline (the `passed` decision above).
  - `passing_idle_time_short_of_a_timer_leaves_it_pending`: None, not
    `Until(100005)`; then 10 where 99,995 was due.
  - `in_real_time_a_link_that_does_not_announce_is_waited_for_until_its_next_look`:
    None, not `Until(999)`.
  - `in_real_time_an_announcing_link_is_waited_for_without_a_look_on_a_schedule`:
    None at 987,000, not `Outside`; then 0 looks at the start, not 1.
    Then a frame, `pass_idle(300)` and `look_at_link` give `time` 301
    on, off the grid, the frame in the buffer, and one look more.
  - `an_announcing_link_is_looked_at_as_a_send_finishes` (loopback) and
    `a_frame_waiting_before_the_link_is_asked_is_looked_at`: the run
    waited on the outside with the frame still in the link. The first
    passed at first because its guest never acknowledged the send, so
    `wfi` never waited; the guest now does.
  - Guards: `in_real_time_the_machine_s_own_work_is_still_skipped_at_once`
    and `in_real_time_with_no_link_and_nothing_to_wait_for_the_machine_still_stalls`
    pass on today's skip, and fail against mutants (own work waited for
    in real time; nothing to wait for always `Outside`).
- rust/core/src/bus.rs, `an_announcing_link_plans_no_look_until_told`:
  `Some(999)`, not None; then None, not `Some(5)`.
- rust/cli/src/live.rs, `turn` against a fake wait and `Live::ready`,
  seven tests: on a `turn` that never waited and a `ready` that never
  sent, all seven failed (no wait where 99.996 ms, forever or 20 ms was
  due; the clock unmoved; no look; no `Link`).
- Mutants, each killed (MEASURED): no look as a send finishes; no look
  at the start; `look_at_link` inert; `net_wake` ignoring a due look;
  the flag never cleared. `next_event` ignoring a due look survives
  every machine test and only the bus test catches it: a chunk always
  runs a round, which takes the look, before `fast_rounds` reads
  `next_event` (TRACED). It stays, so `next_event` says what it does.
- Non-live runs: `examples/net.s` with `--net loop` takes 1,115 steps
  before and after; `cargo test`'s golden transcripts and conformance
  cases, which hold step counts, pass unchanged.

**Gates** (MEASURED on this branch's code, each by its own exit status;
this Mac, stable 1.100.1):
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`:
  clean.
- `cargo test --workspace`: 1,034 passed, 0 failed, 3 ignored (1,018 at
  ea93dfd, and 16 new).
- `cargo test --release -p detrytus-parallel --lib -- --show-output`,
  as CI runs it: 22 passed.
- The wasm32 release build: built.
- The new tests (pace.rs, live.rs's, the bus test) 20 times in a row:
  20 of 20 passed.
- Not run here: Linux, which only CI builds; nothing in this PR is
  platform-specific. Miri does not run the CLI, and the core's change
  adds no atomics.

**A smoke run** (MEASURED, debug builds, not a CPU figure): a guest
sleeping 1,000,000 ticks on a timer, `--live --net user`, stdin from
/dev/null: 15 steps and 1.04 s, exit 1 (the timer was due when `wfi`
ended), against 2,011 steps and 1.61 s at ea93dfd, whose millisecond
waits overran; without `--net`, 16 steps and 1.06 s; not live, 14
steps at once. `examples/net.s` live on `--net loop`: 449 steps, the
frame taken as the send finished, against 1,115 not live. Idle CPU and
throughput are Eelco's to measure.

**Granny's review** (at dadd118: one critical, two important, five
minor; her four tests were kept).
- **Critical: a key typed while every hart waited was answered only at
  the next frame, key or deadline** (MEASURED by her). The idle
  decision is made at the start of a round, against wake state the
  last round left; a key fed between chunks woke the hart later in that
  round, but the chunk still ended idle, and `turn` then waited on:
  for good on `Idle::Outside`, until the timer on `Until`. Fixed with
  one rule in one place, hers: after a round's harts run, the machine
  is idle only if every hart running then still waits with nothing to
  wake it (`can_wake`). Non-live runs never set `idle`, so their step
  counts cannot move (TRACED). Her re-review found the first form of the
  rule (drop `idle` if any hart of the round's order no longer waits)
  panicked when the hart a key woke stopped itself with its removal
  pending, so it was gone from the map ("no entry found for key"), and
  lost the wake when the woken hart ran a second `wfi` at once (`wfi`
  does not look for a pending interrupt). Both pinned in
  rust/cli/tests/idle_wake.rs, failing on the first form (the panic at
  machine.rs:525, and "waits on the outside world at 309 with the key
  unread and hart 0 waiting").
- **Important: a hot-plug change due the round after every hart
  starts waiting** was left out of what the skip waits for (its filter
  keeps only plugs after `now + 1`), so the machine reported
  `Outside`, and the plug woke hart 0 that round. The same rule covers
  it. The late plug the filter gives paced and unpaced skips is older
  than this PR and would change non-live timing: left for a change of
  its own.
- **Important: a link I/O thread that dies hung a machine waiting only
  for announcements**: an idle live run on `Outside`, and, since PR 2,
  parallel mode's device thread. Now the thread tells the machine as it
  panics (a guard made first in `pump`, dropped last), and the machine's
  look finds the lock poisoned and fails. Every way out of `pump` but
  `stop` is a panic, and each comes under the lock: a failed poll(2)
  takes it to panic (TRACED), so there is no other exit to cover.
- **Minor**, all taken: the stale "rounds mode never asks" in
  `Link::wake_with`'s rustdoc and pump.rs's module doc, and threads.rs's
  comment naming `LIVE_NET_WAIT`; "a timer is never early" is now "never
  early by more than a tick per wake" (above, and platform.md);
  platform.md no longer lists `--net loop` among links an idle machine
  sleeps on (empty, it stalls); `Live::take`'s rustdoc says a new size
  ends its wait; `next_event`'s due look stays, with a comment saying
  why nothing reaches it today.

**The review's tests**, each seen to fail at dadd118 for its reason,
then pass (MEASURED):
- rust/cli/tests/idle_key.rs: "waits on the outside world at 309 with
  the key read and hart 0 running"; "waits until 1000008 at 315 with
  the key read and hart 0 running".
- rust/cli/tests/idle_plug.rs: "waits on the outside world at 5 with
  hart 0 running".
- pump.rs, `a_link_thread_that_fails_tells_the_machine`: "the machine
  was told the link failed: Timeout"; without the guard, 3 of 3 runs
  time out, with it 10 of 10 pass. As first written it failed on the
  host side's second pass and was flaky with the fix in (4 of 10):
  `settled` already holds before the thread's first pass, which could
  take the send's poke and never fail. It now fails on the first pass
  after a send.

**Gates after the review** (MEASURED, each by its own exit status):
`cargo fmt --check` and clippy as CI runs it, clean; `cargo test
--workspace` 1,038 passed, 0 failed, 3 ignored; the parallel release
lib, 22 passed; the wasm32 release build, built; the new and changed
tests (pace.rs, idle_key.rs, idle_plug.rs, live.rs's, pump.rs's, the
bus test) 20 times in a row, 20 of 20. The live 1,000,000-tick sleep
with `--net user` still takes 15 or 16 steps and 1.01 to 1.02 s.

**A throughput regression under load, found and fixed** (2026-12-18).
The coordinator's httpbench at c00c2c3 against ea93dfd (5 rounds,
MEASURED): live rounds small 358.7 against 556.4 req/s (0.64), big1
7.19 against 19.10 MB/s (0.38), big4 about 14.9 against 19.7 MB/s;
threads1n unchanged; idle CPU down from about 2% to 0.0 to 0.1%. Two
causes, each found by ablation on an instrumented scratch build (one
httpbench round each; figures MEASURED, single runs):

| build (big1, then small where run)        | big1 MB/s | small req/s |
|---|---|---|
| c00c2c3                                    | 7.10      | 360         |
| no `listen` in live rounds (base's looks)  | 18.55     | 559         |
| announcing, but grid looks planned again   | 12.74     |             |
| idle waits capped at 1 ms                  | 8.94      |             |
| no look as a send finishes                 | 7.08      |             |
| a look after every idle wait               | 7.03      |             |
| cause 1 fixed only                         | 14.92     | 345         |
| cause 2 fixed only                         | 7.56      | 727         |
| both fixed                                 | 22.39     | 752         |

- **Cause 1: a timer due during the machine's own work was waited out
  in real time** (TRACED). httpd sends 19,629-octet segments, each a
  send of about 15,000 rounds, and the guest's timer falls due some
  12,000 ticks in, before the send ends. With a look planned every
  1,000 rounds, ea93dfd skipped toward it unpaced in 1,000-round steps
  ("nor are the link's poll rounds on the way"), so only the last
  fraction of a millisecond was paced. That held only with a link
  looked at on that grid: a plain `--live` without `--net` paced such a
  timer in real time (`set_pace`, ea93dfd main.rs:545-550), as during a
  disk command. An announcing link plans no
  look, so the skip went straight to `Idle::Until(timer)`: a 12 ms
  wait, overshot by about 6 ms on this host (median 5.7 ms), about 31
  times a second, nearly half of the run's wall time under big1. Fix:
  in real time, while the machine's own work is in flight, what the
  program asked for that falls due first is skipped to at once too
  (machine.rs, `skip_idle_time`): a timer compare, a `wrs` deadline, a
  hot-plug change. The clock runs ahead of the host's while the machine
  works, as it does while a hart runs, and waits only when nothing of
  its own is in flight. This is new behaviour, not base's made explicit:
  with a link it extends what the look grid did by accident, and
  without one a timer due during a disk command no longer waits (at
  most one command's time, 1,100 microseconds for one block). The web
  page's pace is untouched. An idle machine has no own work in flight,
  so idle CPU cannot move. Granny's re-review added a test that the
  timer wakes the hart when due, not at the send's end (a skip to the
  end fails it: "the timer due at 505 woke the hart at 1628").
- **Cause 2: every look at a pumped link passed over the host side
  and woke its thread** (MEASURED). With the thread running,
  `Pumped::receive` still ran the host-side pass when nothing waited,
  then poked the thread, which passed again: a datagram, a wake and
  lock traffic per look, and a look comes every 1,000 rounds while a
  hart runs (about 14,000 thread passes a second under big1, the main
  thread in `__psynch_mutexwait`). Fix (pump.rs): with the thread
  running, a look takes only what waits; the thread makes every pass
  and announces what it queues. Taking a frame still wakes the thread,
  as a full queue may let it read again
  (`a_full_queue_leaves_the_rest_in_the_socket_until_taken` fails in
  10 s without that wake). Parallel mode's device thread looks the
  same way and gets the same saving.

**Tests**, each seen to fail before its fix (MEASURED):
- pace.rs,
  `in_real_time_a_timer_due_during_the_machine_s_own_work_is_not_waited_for`
  (TIMED_SENDER: a timer 500 ticks in, a send of 1,614 rounds): "waited
  in real time for a timer due during a send", left 1, right 0.
- pump.rs, `a_look_at_a_link_its_thread_drives_leaves_the_host_side_to_it`:
  "the machine's look passed over the host side", left 1, right 0.

**Gates after the fix** (MEASURED, each by its own exit status): fmt
and clippy clean; `cargo test --workspace` 1,042 passed, 0 failed, 3
ignored; the parallel release lib, 22 passed; the wasm32 release build,
built; the new and changed tests (pace.rs, idle_key.rs, idle_plug.rs,
idle_wake.rs, pump.rs's, net.rs's, live.rs's) 20 times in a row, 20 of
20.

**Confirming httpbench** (MEASURED, 3 rounds, seed 193, ea93dfd as the
control): small 734.5 against 547.1 req/s, p50 9.9 against 13.9 ms;
big1 22.59 against 18.89 MB/s; big4 25.51 against 19.88 MB/s. Every
round won by this branch.
Idle CPU with the idle harness (site.img, 40 s settle, 60 s measured):
`--live --net user` 0.0% and 0.0% of one core (0.01 s and 0.00 s CPU),
`--live` 0.0% (0.01 s).

### 2026-12-18 · Parallel mode's own device latency: a fast drive and a gigabit link (#192, PR 4)

The last of #192's four PRs, closing the open item "Device latency
figures for parallel mode" (#114 stage 3, Not decided). Eelco approved
the design. Labels: **MEASURED**, **TRACED**, **REASONED**.

**The problem** (TRACED at abb8431). Only a block command and a send
take latency (bus.rs `start_transfer`, `start_send`). Parallel mode's
bus counts host microseconds (rust/parallel/src/lib.rs, `Shared::now`),
so rounds mode's figures, read there, made a one-block command 1.1 ms
and a send 100 µs plus a microsecond an octet, about 1 MB/s: the cap
the load benchmark took to be behind the collapse of big transfers
under threads at the default latency (2026-12-17, "Parallel mode under
load", REASONED there, not isolated).

**What changed.**
- **The figures** (in whole microseconds, `realistic` under
  `--threads`):
  - a block command, 20 + 10·COUNT: 30 for one block, 100 for eight;
  - a send, 5 + ⌈(TX_LEN + 24) / 125⌉: 6 for the smallest frame (14
    octets), 18 for a full Ethernet frame (1,514), 163 for the largest
    (19,683).
- **Where the decision lives.** `DeviceLatency::rounds(i64)` is gone;
  `DeviceLatency::block(base, count)` and `send(base, len)` in
  rust/core/src/latency.rs hold every formula, and `or_next` is still
  the one place `realistic` or `none` is decided. `TimeBase { Rounds,
  Microseconds }` says what the bus's `now` counts, and so whose figures
  `realistic` means. It is a field of its own, `Bus.time_base`
  (default `Rounds`), not part of `DeviceLatency`: the command line
  sets `latency` from a word in both modes (main.rs, threads.rs), and
  the clock is the machine's fact, not the user's choice, so neither
  can overwrite the other. `Parallel::new` sets `Microseconds`, so a
  library or test user of detrytus-parallel gets the figures, not only
  `run --threads`. Rounds mode's constants stay in block.rs and net.rs;
  parallel mode's sit beside them (`SETUP_US`, `US_PER_BLOCK`;
  `TX_SETUP_US`, `OCTETS_PER_US`, `WIRE_OCTETS`).
- **Unchanged.** Rounds mode's figures, so non-live timing, step
  counts, golden transcripts and conformance cases do not move.
  `--device-latency` still takes `realistic` or `none`, and its usage
  and error text are as they were: `realistic` means "this mode's
  figures". `none` is still one tick in either mode (1 round, or 1
  µs). The link's look (`POLL_ROUNDS`) is not device latency and does
  not change.

**The figures' sources** (REASONED; none measured here).
- **Gigabit serialisation**: 1 Gb/s is 8 ns an octet, 125 octets a
  microsecond. A frame here has no preamble and no FCS of its own
  (net.rs, `FRAME_MIN`), so the wire's 24 octets besides it are added:
  preamble and start delimiter 8, FCS 4, interframe gap 12 (IEEE
  802.3).
- **The drive**: NVMe at queue depth 1 reads in roughly 10 to 100 µs,
  and streams 3.5 to 7 GB/s (PCIe 3 and 4, four lanes). A block is a
  page, 19,683 trytes, about 35 kB as bits (19,683 × log2 19,683 / 8),
  which takes about 5 to 10 µs at those rates: hence 10 a block, and
  20 of setup, the fast end of a queue-depth-1 read.
- **5 µs to set up a send** (doorbell, descriptor fetch, DMA start) is
  the least certain figure: plausible for a host NIC, not sourced from
  a datasheet. It is small against a full frame's 13 µs on the wire.
- **What the figures bound** (Granny's review, TRACED): throughput only
  for a hart that does not sleep. A hart that polls STATUS sees a
  command finish at its figure (its access catches the devices up,
  `Port::device`, `catch_up`); a hart asleep in `wfi` is woken after
  the host's wake-up lateness besides (platform.md, Waiting: 50 µs
  sleeps take a median 66 to 80 µs, up to 1,827), which is longer than
  6 or 30 µs, so for it the figure is a floor.

**Rejected.**
- **A third word for `--device-latency`** (say `fast`), in the
  approved design: the command line and golden transcripts would
  change. `realistic` keeps its name and means this mode's figures.
- **The clock inside `DeviceLatency`** (`Realistic(TimeBase)`): the CLI
  assigns `bus.latency` from the parsed word after `Parallel::new`, and
  tests do too (guests.rs, idle_skip.rs, lockstep.rs), which would
  silently reset the clock to rounds.

**Superseded.** #114 stage 3's "Latency in microseconds" (D5) and
stage 5's platform.md item "Device latency ... provisional": parallel
mode no longer reads rounds mode's figures as microseconds. Both
entries say so. The 2026-12-13 `--device-latency` entry's
`DeviceLatency::rounds` is now `block` and `send`.

**Tests.** Each new one was seen to fail on inert stubs of the new API
(`Microseconds` returning rounds mode's figures), then pass (MEASURED):
- rust/core/src/latency.rs: the send examples (14 to 6, 101 and 102 at
  the microsecond's edge, 1,514 to 18, 19,683 to 163), "left: 114,
  right: 6"; the block examples (1 to 30, 8 to 100), "left: 1100,
  right: 30". Rounds mode's figures and `none`'s one tick in either
  base are pinned beside them.
- rust/parallel/src/tests.rs,
  `a_parallel_machine_takes_parallel_mode_s_figures`: a one-block
  command and a 14-octet send stored through a Port on a fresh
  `Parallel`, `done_at` 30 and 6; "a one-block command, left:
  Some(1100), right: Some(30)". A mutant that leaves `time_base` unset
  in `Parallel::new` fails it the same way.
- rust/parallel/tests/guests.rs,
  `a_block_command_wakes_a_hart_in_wfi_at_realistic_latency`: its floor
  is now 60 µs (two one-block commands), a lower bound only, so it
  cannot fail on the old figures and is not a guard of the new ones.
- Rounds tests passing: bus.rs's two latency tests
  (`realistic_latency_keeps_the_stated_rounds` edited only in its
  imports, which moved into it), and, untouched, idle_skip.rs,
  pace.rs, lockstep.rs, the conformance suite and the golden
  transcripts.

**Gates** (MEASURED on this branch, each by its own exit status; this
Mac, stable 1.100.1): `cargo fmt --check` and `cargo clippy
--all-targets -- -D warnings` clean; `cargo test --workspace` 1,048
passed, 0 failed, 3 ignored (1,044 at abb8431, and 4 new); `cargo test
--release -p detrytus-parallel --lib`, 23 passed; the wasm32 release
build, built; guests.rs and the new unit tests 10 times in a row, 10 of
10. Throughput under the new figures: measured below.

**Granny's review** (no critical, one important, five minor; all
taken).
- **Important, the docs.** The figures are below the host's sleep
  floor, so platform.md's step comparison held only for a polling
  hart. It now says so (about 700 to 850 steps at 24 to 28 steps a
  microsecond, for a hart that polls: 24 measured for a load and store
  loop in the #114 review, 28 from parallel mode's 256 steps in about
  9 microseconds), and the figures
  paragraph and this entry say the figure is a floor for a hart in
  `wfi` (above).
- **Minor.** main.rs's `device_latency` comment no longer says rounds;
  this entry says the bus.rs test was edited in its imports; a long
  line in platform.md's Options is rewrapped, and its BUSY bullet says
  a driver cannot rely on reading BUSY under parallel mode's
  `realistic` either (6 µs a send, 30 a block; trylobite's netd
  already takes DONE at once, netd.s:275-278, as Granny TRACED);
  send's ceiling holds for `len` of -148 and up, which the comment now
  says, and a `debug_assert` pins `start_send`'s range.
- **Minor, the guards.** `a_parallel_machine_takes_parallel_mode_s_figures`
  now assigns `bus.latency` as threads.rs does before storing the
  commands, and `none_in_a_parallel_machine_is_one_microsecond` (rust/parallel/src/tests.rs)
  pins `none` at 1 µs for a block command and a send. Both pass on the
  code; each was seen to fail under a mutant, then restored (MEASURED):
  - the delay sites reading `TimeBase::Rounds` for `self.time_base`:
    "a one-block command, left: Some(1100), right: Some(30)";
  - `Parallel::bus()`, the path the command line assigns `latency`
    through, resetting `time_base`: the same;
  - `none` ignored in the `Microseconds` arm: "a block command under
    none, left: Some(30), right: Some(1)", and latency.rs's
    `dropped_takes_one_tick_in_either_base`, "left: 30, right: 1".

**Measured by Avasarala** (MEASURED; release builds, Rust 1.100.1,
trylobite 1133a6b's disk, httpbench 3 rounds, seed 193, abb8431 as the
base; this 2P+4E laptop):
- `--threads` at the default latency, 1 hart, base to PR 4: small 148
  to 1,038 req/s; big1 0.63 to 19.2 MB/s; big4 0.69 to 22.4 MB/s. The
  new default is 0.91 to 0.99 of `none` (`none`: 1,048 req/s, 20.4 and
  24.6 MB/s).
- `none` unchanged: a controlled run against abb8431, ratios 0.98,
  1.01 and 1.00.
- 3 and 6 harts at the new default are slower than 1 (small 719 and
  574 req/s; big1 15.9 and 14.2, big4 19.0 and 17.2 MB/s), where base,
  at the old figures, was capped near 0.6 MB/s whatever the count
  (big1 0.63, 0.62 and 0.62 MB/s at 1, 3 and 6 harts).
  Noted only, not caused by this PR (REASONED: the device model is no
  longer the limit, and more harts contend on this 2P+4E host).
- Idle `--live --threads --net user`: 0.1% of a core before and after.
- trylobite #317's setup (small, `--warmup 0`, 6 rounds, seed 317, 1
  hart): 12 errors on both builds; 144 to 944 req/s.

**Gates after the review** (MEASURED, each by its own exit status):
fmt and clippy as CI runs it, clean; `cargo test --workspace` 1,049
passed, 0 failed, 3 ignored (one test more); the parallel release lib,
24 passed; the wasm32 release build, built; detrytus-parallel's tests
(lib, guests.rs, jit.rs) and latency.rs's 10 times in a row, 10 of 10.

### 2026-12-18 · A `wrs` looks before it parks (#201)

#201: under `--threads`, 3 and 6 harts served fewer requests than 1
once #192 PR 4 made the devices fast. Eelco approved the design. Labels:
**MEASURED**, **TRACED**, **REASONED**. trylobite's httpbench, `small`
and `big1`, on detrytus 9d4a472 unless said.

**What it was not.**
- **Not #192 PR 4.** abb8431 with `--device-latency none` falls the
  same way: ratios to 1 hart of 1.00, 0.98, 0.85 and 0.61 at 1, 2, 3
  and 6 harts, against 1.00, 0.98, 0.80 and 0.58 on 9d4a472 (MEASURED).
- **Not the JIT's invalidation or declines.** Counters in a scratch
  build: a code write flushed each hart's JIT once in a run; declines on
  an instruction that does not compile stayed flat; per-hart warm-up
  grew (compiles 1,150 to 4,150), but a hot threshold of 50, not 1,000,
  took 6 harts only from 0.51 to 0.65 of 1 (MEASURED).
- **Not guest instructions.** A per-pc profile at 6 harts against 1:
  user code flat (74.2k against 74.5k instructions a request), the
  kernel 46.6k to 61.2k, mostly `sys_futex` and `rk_pick`; 10% more
  work in all, for 45% fewer requests. A spin in trystd's lock cut
  `sys_futex` by a third and left the rate where it was, 0.99 times
  (MEASURED).

**What it was** (MEASURED, counters in a scratch build, `small`,
`none`). At 6 harts a request cost about 125 `wrs` parks, a hart
waiting on trylobite's kernel lock, averaging 22 µs each, and 221
unparks; at 2 harts 35 parks of 10 µs; at 1 hart none. Each handoff of
the guest's lock cost a host thread's wake while the lock sat free.
With the JIT a request is about 1 ms of guest work, so those handoffs
are much of it; with `--no-jit` it is about 3 ms, and more harts helped
(1.20 times at 2, 1.11 at 6) (REASONED from the figures).

**What changed.** `sleep` (rust/parallel/src/lib.rs) is `sleep_with`
with a poll and a park: a hart in `wrs` looks at its lines, the halt,
its reservation and its deadline for `POLL_WRS`, 20 µs, before it
parks; one in `wfi` parks at once (`poll_for`). It costs a host core
only while a `wrs` waits, which is while a lock is held elsewhere.

**Measured** (3 rounds, each build once a round in a shuffled order;
requests a second, 6 harts unless said):

| build | small, `none` | small, default | big1, `none` | 1 hart small | cores at 6 |
|---|---|---|---|---|---|
| 9d4a472 | 606 | 604 | 15.8 MB/s | 1,042 | 1.50 |
| `wrs` 5 µs | 657 | 596 | 16.4 MB/s | 1,035 | 1.65 |
| `wrs` 20 µs (this) | 708 | 668 | 16.7 MB/s | 1,032 | 1.85 |
| `wrs` and `wfi` 5 µs | 605 | 612 | 16.7 MB/s | 1,044 | 1.68 |
| `wrs` and `wfi` 20 µs | 672 | 644 | 16.4 MB/s | 1,031 | 2.04 |
| `wrs` and `wfi` 50 µs | 715 | 686 | 13.0 MB/s | 1,046 | 2.27 |

20 µs on `wrs` alone takes the gain. 5 µs takes half of it on small
with `none`, and none at the default latency. Looking in `wfi` too buys
no more on the whole for more host CPU: `wrs` and `wfi` at 50 µs edged
small (715 and 686 against 708 and 668) but cost big1 a fifth. `wrs`
alone at 50 µs was not measured. Idle
`--live --threads --net user` stays 0.0 to 0.1% at 1 and 6 harts.

More harts than host cores (the review's question: a `wrs` that spins
can hold a core the lock's holder needs): this branch against 9d4a472,
3 rounds interleaved, `none`. At 12 harts on this 6-core host, small
670 against 614 req/s (1.09 times), big1 16.2 against 16.2 MB/s; the
same rounds at 6 harts, small 729 against 619 (1.18), and 668 against
605 (1.10) at the default latency (MEASURED).

**What is left** (REASONED). 6 harts still serve 0.68 of what 1 does:
trylobite runs all kernel work under one lock, routes every device
interrupt to hart 0, and has one netd and one ipd, so a request's path
stays serial and each hop between harts costs what one hart never
pays. That is trylobite's (trylobite #328). A successful `sc` waking
every hart parked in `wrs` (`Signals::cleared`) is real but now rarer,
as fewer harts park.

**Tests.** `a_hart_in_wrs_sees_a_store_while_it_looks_and_never_parks`
(a store 20 ms in, with a 10 s look and a park that panics) and
`only_wrs_looks_before_it_parks`; each failed with its half undone (no
look; `wfi` given the look).

### 2026-12-19 · A code write drops only its page's compiled code (#203, PR 1)

PR 1 of docs/superpowers/specs/2026-12-19-shared-jit-design.md, which
Eelco approved with rounds mode included and per-hart counts in
`--stats`. Labels: **MEASURED**, **TRACED**, **REASONED**. No timing
here: the spec's measurements come after review, on this laptop and on
coruscant.

**What changed.**
1. **A count a page.** `Ram::code_writes_on(page)`: `PackedRam` keeps
   an `AtomicU64` in each `Page`, beside `code_at` and in its cache
   line (a const assert holds it there); `TryteRam` a map by page. A
   code write bumps the page's count (Relaxed), then the RAM's
   (Release). The RAM's count stays the one load the fetch and
   block-entry paths make. A store that reaches two pages counts on
   each.
2. **Marks current per page.** A page's marks are current while
   `code_at` is no less than its own count: in `is_code`,
   `shared_mark_code` and the packed lowering's `marked`, which loads
   the page's count where it loaded `Ctx::code_writes` (gone, it had no
   other reader); packed.clif changes in those 13 loads and nowhere
   else. `TryteRam` forgets the hit page's marks only. The `clearing`
   protocol is unchanged. packed_threads.rs's race test now makes its
   concurrent code write on the page the harts mark, so it still races
   that page's count; with the lock taken out it lost marks in 3 of 3
   runs (4,218 to 8,979 of 20,000 rounds) (MEASURED).
3. **The JIT keeps code by physical page** (`PageCode`): the page's
   count at its first key's visit, the keys of its blocks and visits,
   and a Cranelift module of its own, made from an instruction set
   found once (`host_isa`, an `Arc`). When the RAM's count has moved,
   an out-of-line walk fences with Acquire and drops every page whose
   count moved: blocks, visits, module. The block-entry path keeps its
   one load and one compare. `fence.i` (`code_drops`), `BLOCKS_MAX` and
   a new RAM still drop everything; the hart's decode cache still drops
   whole on any code write.
4. **Counts in `--stats`** under threads, per hart number after
   `compiled`: `compiles` (blocks compiled) and `drops` (compiled blocks
   dropped, for any cause), summed over a number's lives. No golden
   file records that line (its wall time varies); threads.rs parses it.

**Ordering, as built** (REASONED). Hart A's store hits a current mark
on page P, its words already stored: `P.writes.fetch_add(1, Relaxed)`,
then `code_writes.fetch_add(1, Release)`, then
`P.settled.fetch_add(1, Release)`.
- **The walk.** Hart B loads `code_writes` Relaxed before each block;
  if it differs from what B last saw, B runs `fence(Acquire)` and loads
  each kept page's `writes` Relaxed. If B's load read A's increment or a
  later one (RMWs continue its release sequence), the fence synchronises
  with A's Release and B sees P's new `writes`; an older read leaves it
  for a later block. Only B's thread frees B's modules, between blocks.
- **The note** (review M1, fixed in round 1). A page B first visits is
  noted with its `settled` count, loaded with Acquire, before any of its
  code is gathered. A write it counts was counted on the RAM first, so
  B's later fetches see the RAM's count moved, drop B's decoded code,
  and read the new words. A write still between its counts is in
  `writes` but not in the note, so the walk its RAM count brings drops
  the page. As first built the note read `writes`: a hart could note a
  write whose RAM count had not landed, gather the old words from its
  decode cache (kept by the RAM's count), and keep that block past the
  walk, where the RAM-wide flush before #203 dropped it. A snapshot of
  page counts taken at the walk, the review's suggestion, would not
  have closed it: the walk's own read of `writes` can see a write in
  flight, and a page first seen since the walk has no snapshot.
- **The fetch** (review round 2). A hart's fetch loads the RAM's count
  Relaxed; seen moved, `Hart::fetch_miss` drops the hart's decoded code,
  stamps the count it loaded (once, into a local) and runs
  `fence(Acquire)` before it reads a word. That synchronises with the
  Release of the count it read, so it decodes the stored word. Before,
  a hart could see the count moved before the stored word and decode
  the old one; with the JIT noting per page that code lasted until the
  page's next code write, longer than the RAM-wide flush let it. The
  fence is only on a moved count: not on a hit, an ordinary miss or a
  full cache.
- **What is left.** A hart that was decoding the word as the store
  landed, so read the old word before the store counted, keeps the old
  instruction until `fence.i` or the page's next code write (before
  #203, until a code write anywhere). platform.md says so. Rounds mode,
  one thread, cannot see any of these cases. Native runs cannot show
  these orderings (the litmus table's experience).
  `fetch_after_code_write.rs` models the fetch for Miri (miri-fast.yml);
  no Miri model covers the walk.

**Tests.** Each failed first for its reason. Per-page counts on every
path (packed.rs) against a stub; marks per page on both layouts and a
store over code on two pages (ram_layouts.rs) with marks stale
RAM-wide; `a_code_write_drops_only_its_own_pages_blocks` (same.rs:
pages P and Q, P rewritten five times, also Q jumping into P) dropped
25 blocks, not P's 5; `a_code_write_on_one_page_keeps_other_harts_code_from_other_pages`
(parallel tests/jit.rs) dropped 4, 3 and 5 blocks on harts -1, 0, 1,
not 1, 0, 1 (MEASURED). `a_compiled_loop_that_patches_its_own_page_runs_as_interpreted`
passes on the old JIT, and fails, with the rounds test, when the walk
keeps written pages (40 for 120). The self-modifying-code and `fence.i`
tests pass unchanged. Review round 1 added
`a_block_gathered_while_a_code_write_is_half_counted_is_dropped_once_it_lands`
(port_like.rs, PortLike held between a write's page count and its RAM
count): the old code ran after the write landed (a0 3, not 102) until
the note read `settled`, and fails again with it reading `writes`. And
Granny's `a_code_write_on_one_page_leaves_the_next_pages_store_counted`
(same.rs): P's write must leave Q's marks current; it fails on a layout
whose marks go stale RAM-wide (2250 for 5670). Round 2 added
`fetch_after_code_write.rs`: the real hart, over a memory whose
instruction word is a plain cell, decodes, then waits (Relaxed) for
another thread's store and Release count; under Miri it is a data race
without the fence in `fetch_miss` (seeds 1 to 3, and the default), and
clean with it.

**Left to measure** (the spec's Measurement section): with-exec
against no-exec throughput at 1 and 6 harts; module setup per page,
which a page pays each time it compiles after a write; and the risk
the spec names, `TryteRam` pages whose marks no longer go stale with a
write elsewhere, which keep sending compiled stores to the core.

### 2026-12-19 · One store of compiled code for the machine (#203, PR 2)

PR 2 of docs/superpowers/specs/2026-12-19-shared-jit-design.md, built on
PR 1's per-page invalidation. Labels: **MEASURED**, **TRACED**,
**REASONED**. Measured on the laptop and on coruscant (below).

**Eelco's calls (2026-12-19).** Reclamation by `Arc` count, not epoch
slots. A `fence.i` that dropped the hart's decoded code retires the
whole store. Rounds mode runs the same store and lookaside path, with a
store of its own. #206 (a hart's compiled code leaked when its thread
ended) is fixed by this PR.

**What changed.**
1. **The store** (rust/jit/src/store.rs, generic so Miri runs it with
   stand-in blocks): one `PageSet` a physical page, in a map sharded 64
   ways by page. A set holds the page's settled count of code writes
   when it was made, its blocks and visit counts by key, the keys being
   compiled and the page's module owner. Lock order: a shard's, then a
   set's; a set's is held to look up, count, claim, publish and retire,
   and to take or put in the page's module, never to compile or to make
   the module (a first claim makes it outside the lock and puts it in
   under it; a claim on another key that put one in first wins, and the
   spare is dropped).
2. **The module's owner** (`Code`, code.rs) holds the page's Cranelift
   module; `Drop` runs `free_memory`. Every block holds an `Arc<Code>`,
   the set holds one in its kit, so the last holder frees the module: the
   set, a hart's lookaside, or a block running. That is #206 fixed
   (`code_is_freed_when_its_last_holder_lets_go`, tests/shared.rs).
3. **A lookaside a hart** (`Jit`): key to `Arc<Block>`, and by page the
   set its keys came from. A hit reads one map of the hart's own: no
   lock, no RMW, no `Arc` cloned, no visit counted. A miss visits the
   key in the page's set (`Jit::miss`); a cold key's later visits the
   hart counts itself and takes there in batches (ruling 5, below).
4. **Parallel mode** makes one `CodeStore` in `Parallel::use_jit`, held
   by `Shared`, so it outlives each hart's thread: a hart started
   again or plugged in later starts warm. Rounds mode has its one JIT
   on a store of its own.
5. **A claim a key.** The visit that makes a key hot claims it and
   compiles outside the set's lock; the page's other keys are visited,
   found and claimed meanwhile. A claim ended without a publish (a
   decline, a panic mid-compile, the set retired) wakes its waiters.
6. **`fence.i`**, a new RAM and `BLOCKS_MAX` retire every set
   (`retire_all`): the store's sets, all of them, are unlinked and
   marked retired, and the hart that ran it clears its own lookaside.
   It does not move the RAM's count, so other harts keep the blocks
   already in their lookasides. Another hart lets go of page P's
   retired blocks only on a miss on P (`Visit::Retired`), on a code
   write to P, at its own `fence.i`, at a new RAM, or when its
   lookaside, or the store at its miss, reaches `BLOCKS_MAX` (TRACED,
   lib.rs `miss`, `refresh` and `run`).
7. **Instruction sync.** A hart takes a block from a set (found, not
   compiled by itself) and runs `sync_instructions` before its first
   call of it: `isb` on aarch64, `__cpuid` on x86-64, a compiler fence
   elsewhere. Cranelift cleans the instruction cache on the compiling
   thread only (spec, fact 4). The x86-64 branch was built and run on
   coruscant (x86-64 Linux), in its release build, the workspace's
   tests and the guest litmus (MEASURED); at the MSRV, CI is its first
   check.
8. **`--stats`**: `drops` now counts compiled blocks the hart dropped
   from its lookaside, its own or found in the store; `compiles` counts
   blocks this hart compiled.
9. **No `unsafe impl`.** `Send` and `Sync` for blocks and the store hold
   by their fields (a block's code and tables are not written once it
   is published; its `tlut` tables are its own, #173); a const assert in
   code.rs fails the build if a field stops it. `free_memory`'s `unsafe`
   moved into `Code::drop`; the one new `unsafe` is the `isb` in
   `sync_instructions`.

**Rulings made during the build, by the controller, for the owner to
see.**
1. **The adopt check and the found check.** A hart new to a page
   checks the store's set against the page's count of code writes when
   it first takes it, and retires it on a mismatch (interpret this
   time, no retry). Without it, a hart that never ran page P takes P's
   still-linked old set after a write and runs old code: trylobite's
   exec onto another hart. It applies to sets another hart made.
   `a_jit_new_to_a_written_page_does_not_run_its_old_code`. A hart that
   finds a block in a set (`Visit::Found`) checks the same count against
   the set's first, and on a mismatch drops the page's blocks, retires
   the set and interprets. It applies to blocks another hart compiled
   into any set, this hart's own included: a hart that made a set while
   a write it had seen counted was not yet settled on the page, and
   ran the new word, would otherwise take a block that a hart which had
   not seen the write compiled from the old one, and run the old code
   after the new (found in the final review; failed as `left: Some(101)
   right: Some(200)` before the fix).
   `a_jit_takes_no_block_older_than_a_write_it_has_seen_from_a_set_it_made`
   (tests/port_like.rs).
2. **The claim check.** The compiling hart reads the page's settled
   count itself, with Acquire, before it gathers, and declines if it
   differs from the set's: the hart that made the set read the count
   with its own fence, which orders nothing for this hart's decoded
   code. The adopt check hides it where the set is another hart's, so
   `a_claim_on_a_set_made_before_a_settled_write_declines`
   (tests/port_like.rs) scripts the memory to reach it.
3. **Compiling outside the set's lock, a visit to the key being
   compiled waits.** The plan's `try_lock` and `Busy` decline, and the
   spec's "the others interpret meanwhile", made every hart on the page
   interpret for a whole compile, and the release guest litmus (each
   hart at most one interpreted instruction per 100 tries,
   `INTERPRETED_PER_100_TRIES` in
   rust/parallel/src/tests/litmus/guest.rs; run as `cargo test
   --release -p detrytus-parallel --lib`) failed 3 of 3: 40k to 155k
   interpreted instructions per hart per case, against 8 at base
   (MEASURED in review: release build, the guest litmus test). With the
   claim a waiter waits for the compile of its key, which may itself
   queue on the page's module lock (`Code::module`) behind compiles of
   other keys of the same page: one compile of the key plus any compiles
   of the page ahead of it (REASONED; the Task 5 measurement will check
   it), where at base a hart compiled the key itself. After the fix the
   litmus passes as base does, as the implementer reported: 24 cases at
   8 interpreted and IRIW at 16, the same as base 7176236 (reported by
   the implementer, not rerun here). `a_busy_set_declines` went with
   it.
4. **`writes`** (the JIT's last-seen count of the RAM's code writes) is
   set only in `refresh`, after its Acquire fence. The adopt check
   rests on it: a page count read in `miss` includes every write whose
   RAM count this hart has acted on.
5. **Visits to cold code are counted by each hart, and taken to the
   set in batches.** A miss once took every visit to the set: the set's
   `Arc`, its lock and three lookups in its maps, some hundred host
   instructions a visit where each JIT had counted its own in two
   lookups. Cold visits are a third of the lookaside's lookups in
   trylobite's benchmark (3.21M of 8.39M, MEASURED: counted in an
   instrumented build, rounds mode, packed), and rounds mode ran 1.0%
   more host instructions than base on both layouts. Now a key's first
   visit goes to the set, so a hart finds a block another hart compiled
   at once; while the key stays cold the hart counts its visits itself
   (`Jit::cold`), and takes them to the set every `VISIT_BATCH` (64)
   visits, or at once when they would make the key hot by the set's
   count as last answered. One hart alone makes a key hot on the same
   visit as before; the claim, its wait and compile-once are unchanged,
   as the set still decides. Under threads the set's count lags the
   harts' visits by up to 63 a hart, and a hart that found a key cold
   finds another hart's block for it at most 64 of its visits late
   (tests/shared.rs,
   `a_jit_that_found_a_key_cold_finds_its_block_within_a_batch`).
   Visits a hart holds go with its page's set (a retire, `forget`) and
   with the hart's life; at `BLOCKS_MAX` those taken just before the
   store empties count on the page's next set.

**Ordering, as built** (REASONED). B is inside a block from P when A's
write retires P's set. B holds the block through its lookaside's
`Arc<Block>`, which holds `Arc<Code>`, so the module stands until B lets
go, whoever retired. Retiring unlinks the set from the store, marks it
retired and releases its blocks; the module is freed by `Code`'s `Drop`
in the last holder. A hart parked in `wfi` keeps retired code alive
until it wakes (memory, never a use after free). The block-entry path is
PR 1's: one Relaxed load of the RAM's count and a lookaside lookup. The
Miri model (store.rs `retired_code_is_freed_after_the_last_holder`; run
as `cargo miri test -p detrytus-jit --lib
store::tests::retired_code_is_freed_after_the_last_holder`;
miri-fast.yml runs `store::tests::`) failed under Miri with retire
freeing early (MEASURED, Task 1's sabotage run of the retire path): Miri
reported a data race between the holder's read of the payload and the
free, and the use after free (a dangling box) only with its race
detector off (`-Zmiri-disable-data-race-detector`).

**Tests.** The store's, in store.rs: a set made once a page; one claim
at `hot`; visits brought together count as many; a visit to a key being
compiled waits (and is seen waiting); other keys are not blocked; a
claim dropped unpublished wakes its waiters; a retire during a compile
wakes them and drops the publish; retire unlinks only the set it was
given; a retired set answers `Retired`; retire and `retire_all` free
after the last holder. JIT: tests/shared.rs (two JITs on one store
compile a loop once; the module freed only by its last holder; a JIT new
to a written page runs none of its old code; a JIT that found a key cold
finds its block within a batch); tests/port_like.rs, on scripted counts
(a claim on a set made before a settled write declines; a JIT takes no
block older than a write it has seen from a set it made). Threads
(rust/parallel/tests/jit.rs): harts running one loop compile it once; a
hart started after another ran the code compiles none of it; a page
rewritten again and again while others run it.

**Left to measure, and known.**
- Measured, 2026-12-19 (MEASURED). Matched release builds: base
  1aa3b18, a control copy of it, and PR 2 at d6fb70d (the #328 harness
  on coruscant; the laptop's at 7b4b2eb for the harness, d6fb70d for
  instruction counts and the benchmark's 1 hart). Interleaved, medians.
  - #328 harness (`small`, 8 clients, 30 s warm-up, 10 s window,
    medians of 3), req/s, base / control / PR 2:
    - coruscant, no exec: 1 hart 696 / 711 / 697; 6 harts 753 / 772 /
      839 (6/1 1.08 to 1.20). With an exec before the window: 1 hart
      723 / 724 / 716; 6 harts 782 / 772 / 841.
    - laptop (7b4b2eb), no exec: 6 harts 836 / 832 / 940 (6/1 0.84 to
      1.01); with an exec: 6 harts 793 / 801 / 931. The laptop's 1-hart
      figures move with its P/E cores (930 to 1,041 in one cell).
  - Compiles in a whole run at 6 harts, no exec: about 4,500 to 4,900
    at base, 1,271 to 1,313 with PR 2, where 1 hart makes 1,196 to
    1,269. Each hot block is compiled about once for the machine.
  - trylobite's benchmark, laptop: rounds mode runs the same 154,226,751
    steps on every build, tryte and packed, JIT and `--no-jit`. Host
    instructions (`/usr/bin/time -l`, 3 runs): packed 53.52 to 53.55 G
    at base, 53.35 to 53.39 G with PR 2 (-0.3%); tryte 52.87 to 52.88 G
    against 52.61 to 52.62 G (-0.5%). `--threads` wall, detrytus' own,
    medians: 1 hart 2.383 s base, 2.390 s PR 2 (5 runs); 3 harts 2.480
    against 2.107 s; 6 harts 3.054 against 2.091 s (3 runs, 7b4b2eb).
  - Before ruling 5 (7b4b2eb) rounds mode ran +1.0% host instructions
    on both layouts and coruscant's 1 hart lost 1.5% to 3.6%; ruling 5
    took that back.
  - Coruscant (x86-64 Linux) ran the workspace's tests and the release
    parallel `--lib` tests (guest litmus, 26 passed) at d6fb70d: both
    exit 0.
- `Arc<Block>`'s strong count sits on the line of the block's `f` and
  `insns`: a block's refcount changes only on keep, drop and retire, but
  false sharing on a hot block's line is to look for in the benchmark
  (REASONED).
- One RAM a store is held by doc, not by type.
- A hart waiting on a compile does not look at its interrupt lines or
  the halt for that compile (0.5 to 1 ms) and any compiles of the same
  page ahead of it on the module's lock (REASONED; the Task 5
  measurement will check the queue). At base it blocked for one compile,
  its own.

### 2026-12-19 · `fence.i` keeps the store; found blocks are checked (#203, PR 3)

PR 3 of docs/superpowers/specs/2026-12-19-shared-jit-design.md, on PR
2's shared store. Labels: **MEASURED**, **TRACED**, **REASONED**.

**Eelco's calls (2026-12-19).** A `fence.i` keeps the shared store: it
clears the hart's own lookaside, its pages' sets and its cold tallies,
and retires nothing. That replaces PR 2's call 2 (a `fence.i` retires
the whole store), right only while trylobite runs no `fence.i`.
Revalidation runs on the miss path, not the hit path: a block found in
the store is compared with what the hart now fetches before it is kept,
and the block-entry path gains nothing. A mismatch retires the page's
set and counts no code write, as the other harts have not fenced.
Measured against the worst case: a scratch trylobite with
trylobite#278's stopgap, a `fence.i` on every dispatch, on the #328
harness.

**The design as built.**
1. **`forget_all`** (rust/jit/src/lib.rs) drops `look`, `local` and
   `cold`, counting the dropped blocks, and leaves the store alone.
   `run`'s `code_drops` branch calls it. `retire_all` is now the
   store's `retire_all` then `forget_all`, and runs for a new RAM and
   for `BLOCKS_MAX`.
2. **`Block::pcs`**, the pc of each of `insns`, built in `compile` from
   `gather`'s `(pc, Insn)` list.
3. **`current(hart, bus, block)`** fetches each pc with
   `Hart::jit_fetch` and compares `word` and `advance`: `Some(true)` if
   all are alike, `Some(false)` at the first unlike pc, `None` at the
   first pc that does not fetch.
4. **`miss`, `Visit::Found(Some(block))`:** PR 2's found check runs
   first, unchanged; then `current`, before `sync_instructions`.
   Alike, the block is kept. Unlike, `forget(page)`, retire the set,
   return false: the pc is interpreted this time and the page's next
   set compiles from current code. `None`, return false and keep the
   set: the interpreter raises what it raises. `Found(None)` is not
   checked, and a block this hart compiled itself (`Visit::Claim`) is
   kept as compiled.
5. **Why it is exact** (REASONED). After a `fence.i` the hart's decoded
   code is empty, so each fetch decodes from RAM after the fence's
   Acquire and reads what the interpreter would; a block whose words all
   match is the code the hart would run. The fetches mark the words as
   code; on a mismatch, words before the unlike one may be marked that
   the new code no longer reaches, at worst one extra counted write each
   (a cost, not a fault; `current` keeps address order). Without a fence
   the hart's decoded code may be older than RAM in the best-effort
   window, which is the code the interpreter would run on that hart too.
   Rounds mode never sees `code_drops` move (`STALE_CODE` is false
   there; TRACED).
6. Without fences the check costs a decode an instruction on a miss,
   a key a hart a set's life (REASONED: about 1,290 blocks at 6 harts
   in the #328 harness). After each `fence.i` every key the hart
   touches is found and checked again, so with a fence on every
   dispatch the cost is per fence: a visit under the set's mutex, a
   `current` decode from an empty decode cache and a
   `sync_instructions`, a block (REASONED; the measurement decides).
7. **Known and accepted, not revalidated.** A `None` from `current`
   records no key, so each `run` that reaches the pc checks it again
   while it stays unfetchable; and `Found(None)` (nothing compiles at
   the key) is never checked again. Either needs a change the count
   missed, which is rare.

**Tests.** port_like.rs, scripted (all but the second seen failing at
base; with `current` forced to `Some(true)`, four fail: the second, the
third and the fourth below, and the best-effort test; the first,
`a_fence_i_keeps_the_store`, passes under that mutant and is pinned by
its failure at base, where a fence retired the store):
`a_fence_i_keeps_the_store`;
`a_block_whose_words_changed_uncounted_is_not_taken_after_fence_i`
(passes at base by another route, `retire_all` and a recompile; it
guards the new route, as the `Some(true)` mutant shows);
`a_block_another_hart_compiled_from_old_words_is_not_taken`;
`a_found_block_whose_code_no_longer_fetches_is_left_to_the_interpreter`.
Also port_like.rs
`a_found_block_in_a_set_older_than_a_counted_write_is_not_taken_though_its_words_match`:
review found that PR 2's found check
(`code_writes_on(page) != set.writes`, before `current`) had no test of
its own, since the revalidation catches the case of
`a_jit_takes_no_block_older_than_a_write_it_has_seen_from_a_set_it_made`
too (MEASURED: with the check replaced by `false`, `cargo test -p
detrytus-jit --test port_like --test shared` still passed, exit 0).
The new test has a counted write store the word that was already
there, so the revalidation passes and only the page's count shows the
write; with the check removed it fails (the run returns 1, not 0).
Also port_like.rs
`a_set_another_hart_made_before_an_unsettled_write_is_not_adopted`:
final review found PR 2's adopt check (for a set this hart did not make,
`code_writes_on(page) != set.writes`) unpinned too (MEASURED: with it
made `false && ...` in a scratch copy, `cargo test -p detrytus-jit` and
`cargo test -p detrytus-parallel --test jit` passed, exit 0). In the new
test hart A makes the page's set, its visit cold, and a write is counted
on the page but not settled there, so the claim check alone would pass;
hart B, new to the page, makes the key hot. With the check B retires the
set and interprets (`run` 0, no compile); without it B compiles into the
older set and runs it (`run` 1). B's words are current either way, so no
old code runs: the check saves a compile filed under a count the page
has passed, which a later look, or another hart's found check, drops.
Threads, tests/jit.rs:
`harts_that_fence_between_runs_of_a_loop_compile_it_once` (a loop with
a `fence.i` on every pass: one hart compiles under twice what it does
without the fence, and three harts together under twice one's alone;
at base the run does not end in time, a 60 s timeout, because every
fence empties the store and every pass compiles the loop again).

**Deviations Task 1 made, and their rulings.**
- `fence_i_drops_compiled_code_the_best_effort_missed` changed a line.
  The spec's "interpret this time" makes its old run-count assert
  impossible (the first run after the fence is left to the interpreter,
  where the empty store compiled it at once at base), so it runs `top`
  with `run_top` (interpret if the JIT leaves it). Its guard, that the
  new code ran after the `fence.i` (a0 == 102), is kept and fails under
  the `Some(true)` mutant. Retrying the miss in the same call was
  rejected, as the claim and adopt checks avoid retries on the same
  principle.
- Test 4 is built on a second word that no longer decodes, not on a
  slot of -1 or an unmapped `top`: `run` calls `code_address` on the
  entry pc before `miss`, so those fail before `current` and pin
  nothing, and gather never puts a slot -1 pc in a block. A pc that
  stops fetching while the entry still does is in practice a word that
  no longer decodes.
- `PortLike::fence_i` returns true always, as a `Port`'s does
  (parallel/src/port.rs:279). Before, it returned true only with
  `misses` set. No other port_like test steps a `fence.i` without
  `misses`, so none changed meaning (TRACED).

**Baseline, the reason for the PR** (MEASURED, controller, one run,
laptop, smoke). At base eda4cae, 6 harts, trylobite with a `fence.i` on
every dispatch (a scratch kernel, trylobite#278's stopgap), the #328
harness gave 138 req/s and 1 compile, against 944 req/s and 1,266
compiles on the unpatched kernel. Every fence emptied the store, so
nothing stayed long enough to get hot.

**Measured, 2026-12-20** (MEASURED). Matched release builds: base
eda4cae, a control copy of it, and PR 3 at 5b3bc69. The #328 harness
(`small`, 8 clients, 30 s warm-up, 10 s window, medians of 3,
interleaved), req/s at 1 / 6 harts, base / control / PR 3, on three
scratch trylobite kernels (21ef596): as it is, with a `fence.i` beside
the dispatch path's `fence.vm` (a hart running a slot's new tenant
first: close to trylobite#278's epoch scheme), and with a `fence.i` on
every dispatch (#278's stopgap).

- Kernel as it is, no exec: laptop 997 / 931, 981 / 935, 1019 / 935;
  coruscant 690 / 838, 695 / 845, 699 / 843. With an exec: laptop
  1015 / 934, 995 / 950, 996 / 952; coruscant 703 / 848, 693 / 855,
  692 / 846. Compiles unchanged (about 1,230 to 1,270 at 1 hart, 1,330
  to 1,350 at 6).
- `fence.i` on a new epoch, exec before the window: laptop 843 / 782,
  829 / 802, 1012 / 960; coruscant 549 / 712, 556 / 698, 690 / 844.
  No exec: laptop 1016 / 931, 1008 / 901, 980 / 962; coruscant
  706 / 829, 703 / 834, 703 / 828. Compiles at 6 harts: base 2,545
  (laptop) and 3,346 (coruscant) with no exec, 4,370 and 4,185 with
  one; PR 3 1,277 to 1,292. PR 3 takes back what the fences cost.
- `fence.i` on every dispatch, no exec: laptop 151 / 155, 153 / 152,
  127 / 140; coruscant 122 / 144, 121 / 144, 94 / 111. PR 3 is 10% to
  23% slower than base here. Base compiles 0 or 1 block (every fence
  empties the store, so nothing gets hot) and interprets; PR 3 compiles
  about 1,400, but after each dispatch every block the hart touches is
  found and checked again (the set's lock, a decode from an empty
  decode cache, `sync_instructions`), which costs more than
  interpreting. Eelco accepted this (2026-12-20): the stopgap is not
  what #278 should ship, and the epoch scheme it describes is where PR 3
  pays off. Known cost, left as is.
- trylobite's benchmark, laptop, rounds mode: the same 153,970,196
  steps on both layouts; host instructions (`/usr/bin/time -l`, 3 runs)
  packed 54.42 to 54.48 G at base, 54.42 to 54.50 G with PR 3; tryte
  53.77 to 53.83 G against 53.78 to 53.81 G; `--threads` at 1 hart
  48.39 to 48.83 G against 48.62 to 48.80 G. Within noise.
- Coruscant (x86-64 Linux) at 5b3bc69: the workspace's tests and the
  release parallel `--lib` tests (guest litmus, 26 passed), both exit 0.

### 2026-12-20 · Tryst stage 2: names for generics, traits and the prelude (Task 3)

Name resolution (`rust/tryst/src/resolve.rs`) learns stage 2's items and
paths; the checker does not yet. The decisions that were not obvious:

1. **The prelude is a module, loaded last.** `rust/tryst/src/prelude.tst`
   is read by the loader after the program's own files, as the module
   `prelude`, and every module reads it below its own names, its imports
   and the built-in primitives. What the prelude `use`s (the variants of
   `Option` and `Result`) is in scope too, so the file says what is
   unqualified. A program may not name a module `prelude`. A program's own
   item of the same name hides the prelude's.
2. **The refusal moved from `resolve` to `check`.** The parser still
   notes the first stage 2 construct (`Module::unsupported`); resolution
   now accepts all of it and hands the note on in `Program::unsupported`.
   A name that does not resolve is the resolver's error, as in stage 1.
3. **The compiler-known traits are empty traits in the prelude** (`Copy`,
   `Clone`, `Eq`, `Ord`, `Sync`), so a bound can name them as a
   `Def::Trait`. Resolution refuses `impl Eq for T` and the others by
   pointing at `#[derive]`, and refuses `Sync` unless it is `unsafe impl`
   in the type's own module. A user trait of the same name hides them,
   like any prelude item.
4. **Type parameters are numbered per item.** `Def::TypeParam(item, n)`:
   an `impl` or trait's own parameters first, then each method's in order,
   so `n` is unique in the item. `Program::type_params` has each one's
   name, bounds and method. A `where` bound on a parameter of its own
   generics is that parameter's bound; any other (`S::Key: Eq`, a
   method's word about its `impl`'s `T`) is in `Program::where_bounds`.
5. **Projections** (`S::Key`, `Self::Key`, `T::zero`) resolve to the
   trait's item (`Def::AssocType`, `Def::TraitMethod`, by index among the
   trait's items) and `Program::assoc_of` names the parameter or `Self`
   they project from. A trait impl's methods are not in the type's own
   function table: `Type::m` does not name them, `Trait::m(x)` does.
6. **Coherence** is checked on names: a trait `impl` stands in the
   module of the trait or of the type (a primitive, a tuple and a blanket
   `impl[T] Trait for T` have no module, so only the trait's), and an
   inherent `impl` on a prelude type stands in the prelude. That an
   `impl` gives each method and associated type its trait names, and no
   other, is checked here too; signatures, the second `impl` of one trait
   for one type, and the arity of type arguments are the checker's.
7. **`Self::f`** in an `impl` of a trait names the
   trait's function when the trait has one, as `T::f` does, and else the
   type's own function or variant. A `where` clause is read in two passes,
   bounds on its own parameters first, so its order does not matter.

### 2026-12-20 · Tryst stage 2: generic code, traits and derive in the checker (Task 4)

The checker (`rust/tryst/src/check/`) takes generics, traits, derive,
tuples, `Self` as a type and the methods on primitives; the passes after
it do not yet. The decisions that were not obvious:

1. **A generic body is checked once, against its bounds.** A type
   parameter is `Ty::Param(item, n)` and has what the bounds in scope give
   it and nothing else ("`T` has no `+`"). No body is instantiated in the
   checker; `Typed::calls` records each call's type arguments for
   lowering, in the numbering of `Def::TypeParam` with a trait's `Self`
   last.
2. **Type arguments are inferred per use** (`check/infer.rs`): a
   variable for each parameter the use leaves open, bound by the expected
   result first (as a hint, undone if it does not fit) and then by the
   whole call (ruling Q): the arguments whose type is their own first,
   then each integer literal and variant of a generic enum (`None`,
   `Ok(x)`) against what its parameter has become. So `max(1, x)` with
   `x: Tryte` is `max[Tryte]` and `or(None, x)` types the `None`; a
   literal defaults to `Word` only when nothing in the call gives its
   type. A variable never outlives its use: one still open at the end is
   an error naming the parameter, so no recorded type holds one.
3. **Bounds are checked at the use**, with the caller's own bounds in
   scope, and a bound that fails inside a type names the part that lacks
   it (`Option[Pair[S, Word]]` names `S`). An `impl`'s own bounds apply
   when it is used. A method's `where` on its `impl`'s parameter holds in
   that method only (`WhereBound::method`). A bound on a type with no
   parameter in it is checked where it is written, once every item's
   `where` types are known. A `T: Ord` bound gives `Eq` and a `T: Copy`
   bound gives `Clone` (ruling R), and `#[derive(Copy)]` needs `Clone`
   derived too, as `Ord` needs `Eq`.
4. **The prelude is always in the program.** Task 3's drop of its items
   is gone, and so is the refusal of `Self` as a type. Checked stage 2
   code the later passes cannot take is noted in `Typed::not_lowered` (the
   first by position in the program's own code, never the prelude's), and
   `compile` refuses it after checking, by name ("generics are not
   lowered yet"), before exhaustiveness, the flow checks or lowering see
   it. `?`, `if let`, `while let`, `from`, `unsafe impl` and `const fn`
   are still the parser's refusals, and `builtin::addr`, `addr_mut` and
   the atomic builtins the resolver's, each by name with "(stage 2)".
   `UnsafeCell` and `AtomicWord` stay unknown names until Task 11
   (ruling S).
5. **A type that holds itself through a generic one has no size**
   (`struct L { next: Option[L] }`): the walk follows fields at their
   arguments, and a type met again inside itself at arguments that hold
   its earlier ones (which a type that grows as it nests is) is refused,
   so the walk ends.
6. **Coherence between impls is checked by unification**: two impls of
   one trait overlap when some type is both's, and the second is refused
   naming the first. An impl's methods are compared with the trait's
   after `Self` and the associated types are put in (ruling K).

### 2026-12-20 · Tryst stage 2: `Option`, `Result`, `?`, `if let` and `while let` (Task 5)

The prelude gives `Option` and `Result` their methods, and the checker
takes `?`, `if let` and `while let`; running them waits for
monomorphisation (Task 7). The decisions that were not obvious:

1. **`?` asks the prelude's `Option` or `Result`** of its operand and of
   the function's result, and nothing else: a program's own `Option` is
   not the prelude's. An `Option` needs a function that returns an
   `Option`; a `Result` one that returns a `Result` of the same error
   type, compared exactly, as there is no conversion. Each refusal names
   both types; in a test, which has no result, it says so. The type
   expected of `x?` is passed to `x` as a hint (`Option[want]`, or
   `Result[want, E]` with the function's `E`). `?` takes its operand's
   value, so `a[i]?` on a non-`Copy` element is refused as a move out of
   an element (R33).
2. **`if let` is a `match` with one pattern and a wildcard**, checked as
   one: the pattern's hold comes from the scrutinee, and without an `else`
   the block gives `()`. `while let`'s scrutinee is a `while` condition,
   so a `break` in it with no loop of its own is refused.
3. **The prelude's methods take a default or an error as `sink`**
   (`unwrap_or(sink self, sink default: T)`, `ok_or[E](sink self, sink
   err: E)`): a `let` parameter is borrowed, and the value moves into the
   result. tryst.md 17 had them as `let`; it now says `sink`.
4. **A generic body emits no code until it is instantiated**
   (`Typed::generic_body`: type parameters of its own or of its `impl`):
   `emit` skips it, and only the prelude's reach emit before Task 7 (the
   checker's `not_lowered` gate stops a program's own). Exhaustiveness,
   the flow graph, moves and exclusivity check generic bodies as written,
   so a stage 1 program goes through every pass with the whole prelude in
   it. The move check leaves a generic body's drop flags
   (`MoveInfo::maybe_moved`) to its instances: one whose argument is
   `Copy` needs none.
5. **Exhaustiveness takes a generic type's fields at its type
   arguments**, so `Option[Trit]` needs its three `Some`s; a type
   parameter has no constructors, so only `_` or a binding covers it. A
   tuple is one constructor of its elements. A `let` pattern must match
   every value (`let (a, true) = t;` is refused naming `(_, false)`), and
   an `if let` or `while let` pattern that always matches is a warning.
   The prelude's `Option` and `Result` variants are named bare in a
   witness (`Some(Trit::Zero)`), as a program writes them.
6. **`?`, `if let` and `while let` in a program's own code are noted
   not lowered** (`Typed::not_lowered`), as the other checked stage 2
   constructs are, until Task 7 lowers them; the flow graph does not take
   them yet either.
7. **Ruling Q, the rest**: an argument takes its type from the call when
   it is a literal or arithmetic on literals (check.rs `flexible`, which
   counts characters), or a variant of a generic enum whose values do not
   fix every type argument: `None`, `Some(1)` and `Ok(x)` do, `Some(x)`
   does not, and is typed first with the arguments whose type is their
   own. So `max(1 + 1, x)`, `max('a', x)`, `pick(None, Some(x))` and
   `two(1, Some(x))` with `x: Tryte` all check.

### 2026-12-20 · Tryst stage 2: projections and generics in the move and exclusivity checks (Task 6)

The flow graph takes everything the checker does: tuples, `?`, `if let`,
`while let`, `let` patterns, trait default bodies and functions that
return a projection (`from`, section 19), and `compile` runs the move and
exclusivity checks before the not-lowered gate. The decisions that were
not obvious:

1. **A call that returns a view is a borrow of its `from` argument's
   place**, as `a[i..j]` is of `a`'s: bound by `let` it is a projection
   held in the local, shared or exclusive as the `from` parameter is, for
   as long as the local lives; passed straight to a call it is borrowed
   until that call. The place is the argument's as written (`k`, not
   `k[..]`), marked as standing for a part it does not name (the
   or-pattern `cut`), so whatever is reached through the view is taken to
   be all of `k`. A view of a view holds the first one's place.
2. **A view of a temporary is refused** where it is bound (`let w =
   make().words();`): the temporary ends with its statement, and the
   view would outlive it. Passed straight to a call
   (`total(make().words())`) it stands (ruling V): a temporary lives
   until its statement's outermost call returns, which lowering keeps
   (Task 7), and tryst.md 7's "until the call returns" is reworded to
   say so (Task 12).
3. **What a `from` function returns is checked in the flow graph**, where
   places are followed: each slice that reaches the return, through
   blocks, `if`, `if let` and `match`, must be reached from the `from`
   parameter through places, views held in locals, and calls that return
   views of it. A field copied out first (`let d = k.data;`, or a pattern
   binding a Copy part) is a local of its own, so `d[0..1]` is refused; a
   string literal is too.
4. **`from` lives in the signature** (`Sig::from`) and is checked there:
   the result must be a slice, and the parameter `self` or a `let` or
   `inout` one; without `from` no function returns a slice, and an
   `extern fn` never does. An impl's method must have its trait's `from`.
   A view bound by `let` from an `inout` parameter writes through without
   `mut` (its local is a mutable place, and `let mut` on it is refused);
   one from a `let` parameter is read-only, as `a[i..j]` is.
5. **The smuggled borrows stay the checker's**: a slice as a tuple
   element, a type argument (`Some(k.words())`, `id(a[0..2])`), an array
   element or a field is refused where the type is made, before the flow
   graph sees it, so no borrow is ever a value.
6. **`?` forks**: one branch ends every scope and leaves the function, as
   a `return` does; its operand is moved. `if let` is a `match` with a
   wildcard, and `while let` a loop whose head reads the scrutinee and
   binds the pattern for the round.
7. **A trait method called by path takes its receiver first**
   (`Tr::poke(inout s, 1)`), with the receiver's mode; the methods with no
   signature (`len`, `clone`, the methods on primitives) read their
   receiver and their arguments. A comparison (`==` to `<=>`) reads its
   operands where they are: it is none of section 8's moves, so a
   non-`Copy` `Eq` or `Ord` value, or a bounded `T`, is usable after it.
8. **Generic bodies and trait default bodies are checked as written**: a
   `T` without `Copy` moves on use, one bounded `Copy` is copied. A
   trait's default body is generic (`Typed::generic_body`), so its drop
   flags are its instances'. `compile` runs exhaustiveness, moves and
   exclusivity, then the gate, so a generic program gets its move and
   borrow errors (with the warnings) before "generics are not lowered
   yet". `from` itself needs no gate: lowering already gives a slice
   result as two words (abi.md), and a run test holds it.

### 2026-12-20 · Tryst stage 2: methods on primitives, overflow in test builds, and deep expressions (Task 8, #164)

Lowering takes the methods on `Tryte`, `Word` and `DWord` (section 20),
and a test build traps `+ - *` that leave their range (section 21). The
decisions that were not obvious:

1. **How an overflow is seen.** A word sum's is its carry, the
   `tcons(sign(a), cmp(b, sum))` that `DWord` addition already used for
   its low words; a difference is a sum with the negated operand, which
   is exact in a balanced range; a word product's is its `mulh`, non-zero
   exactly when the product leaves a word. A `Tryte` operation is exact
   in a word and overflowed where cutting it to nine trits changes it. A
   `DWord` sum overflowed where its high words' two carries (theirs, and
   adding the low words' carry) do not cancel. A `DWord` product fits
   exactly when the divisor is 0 or dividing the wrapped product by it
   gives the multiplicand back: a product that wrapped is off by a
   multiple of 3^54, more than twice any divisor. That costs a call of
   the division helper per `DWord` product in a test build, which is
   where the check lives; the plain build is unchanged.
2. **One list of panics per function**, label and message, made on first
   use: the bounds check's and the overflow's share it.
3. **trynum's model says where it wraps**, with `wrapping_*`: its
   generator and the operators it compares with the trit model. Its tests
   run as a test build, so they now trap where they relied on wrapping.
4. **The not-lowered gate is gone**: methods on primitives were its last
   user.
5. **#164: the compiler runs on the main thread's 8 MB** (ruling B), not
   256 MB. A debug build's frame holds every match arm's locals at once,
   so the functions each pass recurses through on an expression were 8
   to 16 KB a level. Only chains (operators, `as`, calls, methods,
   fields, indices, `?`) reach the parser's 1,000 levels; everything else
   nests through its 128-level limit. So in resolution, checking, the
   flow graph and lowering, the chain kinds stay in the recursive
   function and the rest move to one `#[inline(never)]` function beside
   it, which leaves 1 to 7 KB a level. Most 1,000-level chains take at
   most about 5 MB in any pass, and the worst mixes of 128 nested blocks,
   arrays or arguments with chains between them about 4.5 MB. The
   costliest found is a chain of user methods returning a struct
   (`s.f().f()...`, a call and an aggregate result a level): 998 levels
   overflow 6 MB and pass in 7 MB, so 8 MB leaves 1 to 2 MB of margin
   (tests/deep.rs holds it, plain and through a generic impl). The 1,000
   cap and its message stay; the explicit stacks the issue also lists
   were not needed.
6. **An array literal was checked twice a level.** With no expected type
   its first element gave the element type and was then checked again,
   which doubled the work at each level of nested arrays (`[[1][0]][0]`):
   30 levels did not finish. It is checked once now. Found while probing
   #164's mixed shapes.

### 2026-12-20 · Tryst stage 2: the bare machine's memory map (Task 9)

A Tryst program on the bare machine had its code from page 2 and its
stack below page 4, with a reserve that made a program too big for the
gap fail to assemble. Too small for tryfs's in-memory disk (243 blocks,
1,594,323 words), and the reserve guarded only the build: at run time a
deep frame went on down into the code (an illegal instruction at
pc 66843). The decisions (tryst.md section 9):

1. **The stack sits low and the boot page guards it** (ruling AA).
   Pages 1 to 243 hold the stack, from the top of page 243 down; the
   statics of zeros come next, then the code and the other data. A
   program runs in ring +1, never translated (isa.md 9.5), so a guard
   page beneath a stack at the top of RAM would need paging and ring 0
   in the start code, or a check in every prologue. The boot page
   refuses stores already, so an overflow stops with cause +3, with no
   check in a frame under a page. 243 pages (3⁵) is room for a deep
   chain of aggregate temporaries, and pages cost host memory only once
   written.
4. **A frame of a page or more is probed** (ruling AD, review round 1).
   Such a frame let `sp` step from page 1 over the boot page, and its
   stores then reached the console, power and hart controller pages: a
   run ended with a clean exit, its status the power-off register's.
   tryfs's block is a page, so that is the port's normal shape. The back
   end's prologue (detrytus-tc `alloc`) stores, before `sp` moves, to the
   word just below it, then a page lower at a time, top down, then at
   the frame's bottom. The guarantee rests on the first probe being
   within a word of `sp`, on every frame's saves sitting within a word
   of its caller's `sp` (a frame under a page stores its first save,
   `ra` or in a leaf its first saved register, at its top), and on a
   call's stack arguments being stored top down (review round 3: stored
   bottom up, 16,400 of them stepped over the boot page and the run
   ended in a clean exit through the power-off register): then every
   `sp` the stack reaches has a store within a word of it, no two
   stores are more than a page apart, and the first store
   below page 1 lands in the boot page. A first probe a whole page below
   `sp`, as in round 1, stepped over the boot page under a caller whose
   locals were written only after its call, leaving its lowest store
   most of a page above `sp` (review round 2: a fault at page -5 after
   zeros were stored into pages -1 to -4). One store per page of a large
   frame, and one more; smaller frames are as they were, Trice's and
   Rust's included, so no golden changed.
5. **The reset code checks the RAM** (ruling AE). It runs on the boot
   page, which every machine has, and compares the RAM size register
   with the page of the program's last tryte (`tryst$end`, a label: the
   program's size is known only once it is assembled, so the map cannot
   give it as a constant). Too few pages, and it prints how many the
   program needs and stops with status 1, rather than run a program part
   of which was never loaded.
2. **A static of zeros is reserved, not stored** (ruling AB). The
   compiler decides from the initialiser (a repeat by its element, so a
   large array costs no more than one) and gives the symbol an address
   with `.equ`, counting up from page 244; the program section starts
   after the last. The assembler has no unstored space after a label, as
   labels are not constants while it lays a program out, so the compiler
   places these statics, not the assembler. Only what is certainly zero
   counts: `false` is −1, and a call of a `const fn` is stored.
3. **The map is the compiler's**, `emit/map.rs`: it writes the stack's
   pages and the program's address as `tryst$` constants before the start
   code, which reads them. A Tryst name cannot hold `$`, so nothing
   clashes.

### 2026-12-21 · Tryst stage 2, built

Stage 2 of Tryst (`docs/tryst.md` sections 13 to 23) is built:
generics, traits and derive, tuples, the prelude's `Option`, `Result`
and `?`, functions that return a projection, methods on primitives,
overflow traps in test builds, the memory map, atomics and the `Sync`
rule. The entries for Tasks 3 to 9 above hold their own decisions; this
one holds those of monomorphisation, the atomics and the cells, which
have no entry of their own, and the calls that cross tasks.

1. **tryst.md goes to 0.4.** Task 1 wrote 0.3 before anything was
   built, and the language's meaning has moved since: `amotlut` takes
   the word it combines, `amotlut(p, w, table, o)`, as isa.md 7.9's
   two-input form needs; `load` and `store` are builtins; an `Order`
   parameter is never `inout` or `sink mut`, never a receiver, and is
   written `Order` in a trait; `compare_exchange` returns a `Result`; a
   temporary lives until its statement's outermost call returns; a
   literal argument takes its type from the whole call; `Copy` needs
   `Clone`; and the bare machine's memory map is new. The docs pass also
   found section 6 saying a `const` may call a `const fn`, which none
   can (a `const fn` gives a struct or enum, a `const` is a scalar), and
   that several missing features were refused without naming them
   (item 11).
2. **One instance per set of type arguments and `Order` values**
   (`lower/mono.rs`). The worklist starts from the program's own
   functions that are neither generic nor take an `Order` (the
   prelude's are code only where called) and follows calls breadth
   first, so an instance's depth is its shortest chain. A symbol is the
   compiler's spelling, a legal assembly label (ruling F): `max$Word`,
   `bump$Acquire`, a trait
   method under its trait (`Shape.area$Sq`, so an inherent `Sq.area`
   cannot clash), with the characters a label cannot hold escaped so
   the spelling is one to one. A loop whose type arguments grow is
   found as it closes (an expanding-cycle test, as ECMA-335 II.9.2
   describes) and has its own message (ruling W): at depth 2, "deeper
   than 64 levels" misled. A cap of 65,536 parts per instance's types
   backs the test where it gives up, so no program makes the compiler
   build types past its memory; an instance larger than memory is
   refused at the call that makes it.
3. **Frame slots are never reused** (ruling V), so a temporary passed
   to a call lives until its statement's outermost call returns:
   `two(mk(1).words(), mk(50).words())` reads both views. Rust behaves
   so, and the port passes views straight to calls. Reusing slots later
   has to keep that span.
4. **Derived `Clone` is a copy of the value's trytes.** Stage 2 has no
   heap and no `Drop`, so field by field and tryte by tryte are the
   same. It is revisited when either arrives.
5. **An `Order` parameter is a compile-time parameter** (ruling E). The
   ordering is bits of the instruction (`.aq`, `.rl`, `.aqrl`) and the
   ordered load and store are different fences, so an `Order` known
   only at run time would cost a branch per atomic. Each call passes a
   constant, a variant or the caller's own `Order` parameter, and the
   function is instanced per value, as a generic is per type. What
   follows from it:
   - A call sees a trait method's signature as the trait writes it, so
     an `impl` parameter that becomes `Order` through an associated
     type is refused at the `impl` (ruling AJ): a caller through a
     generic would not know to pass a constant.
   - An `inout` or `sink mut` `Order` parameter is refused where it is
     declared (ruling AK), as each instance is made at one value.
   - A receiver of type `Order` is an ordinary value and cannot feed a
     builtin (ruling AL): instances key their other parameters, and an
     `AtomicWord`'s receiver is the cell, not the ordering.
   - An `extern fn` taking an `Order` has no body to instance, so it
     receives the value at run time, as any enum argument: the address
     of a copy of its tag, 0 for `Relaxed` to 4 for `SeqCst`. Its calls
     still pass constants.
   - An ordering `load` or `store` cannot take, reached through a
     parameter, is refused at the call that makes the instance, the
     user's call for `AtomicWord::load(Order::Release)`.
   - The constant is still passed as an argument, so an instance stays
     an ordinary function under abi.md; one that only hands it to
     builtins, as `AtomicWord`'s methods do, never reads it (deferred,
     below).
6. **The atomics map as detrytus#116's recon** (rulings AH, AI): the
   suffixes above, `load` and `store` with fences (Acquire `lw; fence
   r, rw`, Release `fence rw, w; sw`, SeqCst a fence more on each), all
   in `lower/atomic.rs` so `AtomicWord` only wraps them. The back end
   (`detrytus-tc` `alloc`) now records what each atomic reads and
   writes, and forgets the global loads it would reuse after any atomic
   or `fence`: before, a load after a fence could reuse one from before
   it, a latent fault for `detrytus ll`'s acquire fences too.
7. **`fetch_add` wraps in every build**, as the machine's `amoadd`
   does, where `+` on a `Word` traps in a test build (section 21). An
   atomic counter is modular, and trapping would need a `cas` loop in
   test builds, so the instruction under test would not be the one that
   ships.
8. **`UnsafeCell` and `AtomicWord`** (Task 11, ruling AM).
   `UnsafeCell::get` is safe to call and its pointer needs `unsafe` to
   use: Tryst has no `unsafe fn`, and a raw pointer does nothing
   without `unsafe`. `get` gives the address of the cell itself, never
   of a copy, because a `let` borrow of an aggregate is passed by
   address and a cell is neither `Copy` nor `Clone`. `compare_exchange`
   returns `Result[Word, Word]`, as Rust's does and as the port reads,
   where 0.3 had the old word. `UnsafeCell::new` and `AtomicWord::new`
   are `const fn`s (rulings C, H, L): a body of one literal, expanded
   into a `static`'s data at compile time, so a static can hold an
   `AtomicWord` though its field is private. A raw pointer cast from a
   constant is a constant, so a static can hold one. The prelude's
   functions are code only where a program calls them, else every
   program carried `AtomicWord::new`.
9. **The `Sync` rule in its concrete form.** A type is `Sync` unless it
   holds an `UnsafeCell` or a raw pointer, directly, through fields or
   through type arguments, and has no `unsafe impl Sync`; the search
   stops at a field whose type has one (ruling I), so a struct holding
   an `AtomicWord` is `Sync`. Only a non-`mut` static is checked, since
   statics are the only data threads share in stage 2; `static mut` is
   `unsafe` already. A bound cannot name `Sync` yet.
10. **A word futex, recorded for trylobite.** Stage 2 has no lock type.
    A lock a Tryst server builds on an `AtomicWord` spins on
    `compare_exchange`; to sleep while held it needs a futex keyed by
    that word, and whether trylobite's `sys_futex`, which trystd's locks
    use today, takes one is for trylobite's port to settle (#116 left
    it open). Not built, as the design said: stage 2's proof needs no
    lock. Tryst has no `wrs` builtin either.

11. **What stage 2 lacks is refused by name, in one form** (ruling AN):
    `WHAT is not supported yet (WHEN)`, from `error::not_yet`, where
    `WHEN` is the stage or, where the design names none, what it waits
    on. The docs pass found `Drop`, `Send`, `Vec`, `Box`, `String` and
    the operator traits refused as unknown names, a match guard and a
    macro call as syntax errors, `use std::..` as a missing module and
    `&x` with no pointer to `builtin::addr`, against the plan's rule
    that each be refused naming it and its stage. Now:
    - stage 3: a closure, a match guard, `Drop`, `Send`, a `Sync`
      bound, `Vec`, `Box` and `String` (as needing the heap), and the
      operator traits (`Add` to `IndexMut` and the `Assign` forms);
    - "whether macros come at all is a later decision": a call `m!(..)`
      or `macro_rules!`, as the stage 2 design says of macros;
    - "until a second crate moves": a `use` whose first name the root
      module does not have (the message keeps saying so, as a `use`
      path starts at the root), a path from `std`, `core` or
      `alloc`, and `extern crate foo;`, as the design says of crate
      imports;
    - `dyn`, `async` and `await` keep "not planned for Tryst", as the
      design has them; `&x` and `&mut x` point to `inout x`,
      `builtin::addr` and `addr_mut`, since they are not later features.
    A name is refused only when the program leaves it unknown (the
    resolver asks after the program's own names), so a program's own
    `Vec` or module `std` works. Match guards and operator traits had
    no stage in the design; ruling AN gives them stage 3. A function
    pointer type, `fn(Word) -> Word`, takes the form with "no stage
    planned", as tryst.md 12 has function pointers, and so does a type
    alias, `type X = Y;`, which no design names. tryfs has three
    (`Error`, `Result[T]`, `Slot`); the port writes the types out until
    the owner gives aliases a stage. A path from `prelude` is refused
    as the prelude's names need none, and a program's own `Order` or
    `Sync` is told from the prelude's in the message.
12. **A tuple has two or more elements** (ruling D). `(a,)` is refused
    and `(a)` is `a` in parentheses. A one-element tuple buys nothing
    the port needs, and a struct of one field says the same more
    plainly; it is easy to add later, where taking it away would not
    be.
13. **Nested copies keep their labels apart** (ruling AP). The back
    end (`detrytus-tc` `alloc::inline`) renamed only the labels under a
    callee's own name when it copied the callee into a caller, so the
    labels of copies the callee held of its own callees (`mx$1_1`) came
    along unchanged. Tryst keeps every function's own code, so `big`'s
    code and its copy in `main` both defined `mx$1_1`, and the program
    failed to assemble: section 13's own example did, and review found
    the fault on main at c88dd64 too. Trice drops a function that is
    copied wherever it is called, which hid the fault there; one that
    something else names (an `asm` block) stays, and met it too. Every
    label the copied body defines is renamed now. No golden moved.

**Deferred, still**

- A bound naming `Sync` (`T: Sync`) is refused (stage 3).
- A call of an `Order`-instanced function stores the constant `Order`
  argument, which the instance does not read: a dead store per call.
- A tuple literal is not a constant, so a `static` cannot hold one.
- Compile time is roughly cubic in the depth of an instance chain,
  which the 64-level limit bounds.
- Trice's `long_call` and `detrytus ll`'s lowering store a call's stack
  arguments bottom up, so the boot page's guard against a stack
  overflow (Task 9) holds for Tryst only.
- A reserved static of zeros has no label, so the debugger's `where`
  shows its addresses unnamed.
- `t.01` is read as `t.1`.
- `impl Tr for [Word] {}` is accepted, though a slice cannot be a
  receiver anyone calls it on.
- Two blanket impls that need each other give no cycle message.
- A view of a `static mut` is not tracked by the exclusivity check: it
  is reached only in `unsafe`, the program's to answer for.
- A call's bound errors are reported after its argument errors, so an
  argument error can hide the bound that caused it.
- A generic struct literal as an argument is not typed from the rest of
  the call, as a literal or a variant is (ruling Q).

**Still refused without the form**

- A tuple literal in a static's initialiser says "this is not a
  constant expression"; calling a value that is not a function says
  function pointers are not supported yet, and a pointer to a slice is
  named, both with no stage; `for` over anything but a range says
  iterators come with stage 3; `Iterator` and the other traits of
  stage 3's library are unknown names.

### 2026-12-21 · Tryst stage 3, part 1: the design in the specification

`docs/tryst.md` goes to 0.5 with sections 24 to 28: closures and the
`Fn` traits, iteration, borrow-holding types, crates and the server
section, and section 12's list of what is missing is brought in line.
The design is the stage 3 design in `docs/superpowers/specs/`; this
entry records why the language came out as written, so that part 2
(`Drop`, the heap, `Show`) and later readers need not rediscover it.

1. **A closure is `fn(x) x + 1`, not `|x| x + 1`.** `fn` already means a
   function, and `|` keeps its one meaning, tritwise union
   (tryst.md 12.1: each symbol means one thing). `x => x + 1` was the
   third choice and lost because `=>` ends a match pattern. Parameters
   take the modes of any function's (`fn(inout a) ..`), and both the
   types and the modes are optional, read from the bound the closure
   meets; a mode that is written is checked against it, so `fn(d)
   d.free = true` given for `FnMut(inout Dev)` needs no `inout`.
2. **No reference type, so borrows are passed down and never handed
   back.** The comfortable Rust shape, `v.iter().position(|d| ..)`,
   needs an iterator that yields a reference to one element, which is a
   reference type in all but name, and the language design left those
   out so that there are no lifetimes. A one-element borrow `Ref[T]`
   would have ported Rust's chains almost as they stand, and was
   refused for that reason. Instead the borrow goes down: `for d in v`
   binds each element as a `let` borrow and `for inout d in v` as an
   `inout` one (the slice is exclusively borrowed for the loop, so the
   exclusivity rules of section 7 apply with nothing new), and the
   slice methods take a closure whose parameter is that borrow.
   `Iterator` yields owned values only (ranges, a copy of each element
   of a `Copy` slice, indices), because an owned item needs no borrow
   to be returned. fsd's `self.devs.iter().position(|d| ..)` becomes
   `self.devs.position(fn(d) ..)`.
3. **`Fn`, `FnMut` and `FnOnce` are compiler-known traits written in
   bounds only, and closures are monomorphised.** As `Copy` and `Eq`
   are known, they have no `impl`; each closure has a type of its own
   that cannot be written, and each call site gets its own instance of
   the function it is passed to. Nothing is boxed and there is no `dyn`,
   as stage 2 set out. A function item meets any bound its signature
   fits, since nothing in the proof needs a function pointer type,
   which stays refused with no stage planned. The mode a parameter
   holding a closure takes follows what the call does to it: `let` for
   `Fn`, `inout` for `FnMut`, `sink` for `FnOnce`, so calling a `FnOnce`
   twice is the move error of section 8 with no rule of its own. A
   closure literal for an `inout` parameter is written without `inout`
   (decision made in the document: it is a temporary, and the literal
   has no place to mark).
4. **A closure captures by its use of each name, and a closure that
   captures a borrow is borrow-holding.** A read is a `let` borrow, a
   change an `inout` one, a move a move, which fixes `Fn`, `FnMut` or
   `FnOnce`. A closure holding a borrow follows the one rule of
   decision 5, as a slice does: it may go to any parameter, `sink`
   included, and into a field of a borrow-holding type, and is refused
   when returned (except by `from` or a `sink` pass-through), put in a
   collection or a field of a type that is not borrow-holding, or kept
   past its block. Those places are what "escapes" means. The first
   draft made a closure passed to `sink`, or stored in a field, capture
   by move only; that would have refused every adapter and
   `Option::map` over a borrowed slice, and contradicted the design's
   block-local rule, so the one rule won. A read of a `Copy` value is
   the exception, settled while the checker was built: it copies the
   value in when the closure is made, so `fn(x) x + k` holds no borrow
   of `k`, may leave `k`'s block, and leaves `k` free to change (the
   closure keeps the old value). The first text made such a read a
   borrow too, which refused a closure over a counter or a constant in
   every place a borrow cannot go, for no safety it bought: a `Copy`
   value holds no slice. A change of a `Copy` local is still an `inout`
   borrow, since the change must reach the place, and a read of a value
   that is not `Copy`, or of a `Copy` part of one, is still a `let`
   borrow of the whole.
5. **Borrow-holding types are inferred, never written.** A struct, enum,
   tuple or closure that holds a slice, or a value that does, is
   borrow-holding, as `Sync` is inferred (section 23): no new syntax,
   no lifetime. It lives in a local until the end of its block, like a
   projection, and never in a field of a type that is not itself
   borrow-holding, a collection, an escaping closure or a return other
   than a `from` projection. This is what lets `Copied`, an iterator
   over a `Copy` slice, exist without a stored reference. The `from`
   projection of section 19 is extended to a borrow-holding result
   type, and a borrow-holding value moved in through a `sink` parameter
   may come out inside a new one, which is how an adapter returns the
   iterator it was given (decisions made in the document: the design
   says only "a return other than a `from` projection"). Giving one to
   a `sink` parameter is safe because nothing the callee can store it
   in goes unseen: a closure's body treats its captures as parameters,
   which it cannot assign a borrow to, and a call of generic code (or
   of a value whose body is not known here) treats each `inout`
   argument of a borrow-holding type as assigned each `sink` argument
   that holds a borrow, at the call, where the types are known.
6. **The adapters are the ones the proof uses.** `map`, `filter`,
   `enumerate`, `take`, `sum`, `count`, `all`, `any`, `position`,
   `find`, `max` and `min` on iterators, and `map`, `and_then`,
   `is_some_and`, `is_none_or`, `unwrap_or_else`, `ok_or_else`,
   `map_err` and `filter` on `Option` and `Result`, written in Tryst in
   the prelude with default bodies, not Rust's library; others come as
   later code needs them. `sum` needs no new bound syntax: a prelude
   trait `Sum` (`zero`, `add`), implemented for `Word`, and `where
   Self::Item: Sum`; `max` and `min` use `Self::Item: Ord`. On a slice
   the closure-counting method is `count`, as the design names it, and
   there is no `find`: with no reference to an element it would equal
   `position`. `a..b` is a `Range` where a method is called on it or a
   `for` takes it, and stays out of other places.
7. **A crate is named to the compiler and used by its name.**
   `--crate NAME=PATH`, repeatable, and `use NAME::module::Item`. Its
   paths start at its own root, as the program's do, and its symbols are
   prefixed `NAME$`, so one image holds several crates and two may
   define one name. `pub` is the boundary, as between modules. The
   command names every crate once and a crate says which it uses, so no
   crate needs to know where another lives. Coherence is unchanged: an
   `impl` stands in the module of its trait or type. A root module and a
   crate of one name are an error (decision made in the document). The
   refusal stays for `extern crate`, `std`, `core`, `alloc` and a
   first name that is neither a module nor a named crate, as a plain
   error that names `--crate`, with no stage to wait for.
8. **A server section is assembly that a host includes.** A section
   (`-S` with a prefix) leaves out the start code and the test runner,
   prefixes every symbol the program defines with `PREFIX$`, leaves
   `extern fn` and `extern static` names as written, and keeps the root
   `pub fn`s as entries. fsd stays a section of the boot image, so its
   symbols must not clash with the host's and its entries must survive
   without callers. `extern static` is new: a section reaches the
   host's buffers by name, read and written only in `unsafe` like a
   `static mut`. `-S` is the assembly output the command gives today
   without `-o FILE.dti`, made a flag that `--section` can require, and
   refused with a `.dti` output (decision made in the document).
9. **fsd's mode bits are arithmetic.** The Tryst fsd reads bit k of a
   mode as `mode / 2^k % 2`, so no binary type comes in. The numbers on
   the disk do not change: the kernel and every program read them.

No ABI change is written here: how a closure is laid out (an anonymous
struct of its captures) and how a `Fn` call lowers are the builder's,
and `docs/abi.md` takes them, with a version bump, if they change
anything it states.

### 2026-12-21 · Tryst stage 3, part 1: closures compiled (abi.md 0.4)

abi.md goes to 0.4 with section 2.6, how a closure is laid out and
called. Nothing it said before changes; the section is new.

1. **A closure is a struct of what it keeps, one field per capture.** A
   copy or a move is the value itself. A borrow, `let` or `inout`, is a
   pointer to the place, except a borrowed slice, which is a view
   already and is kept as its address and length. Keeping a `let`
   borrow of a scalar by value was the other choice (it is what a `let`
   argument does): nothing can change the place while the borrow lives,
   so the value would read the same. It was not taken, because it makes
   the closure's layout depend on whether a type is a scalar at each
   instance, and `builtin::addr` of the capture would name the copy.
   Only a value that is not `Copy` is ever borrowed by a read, so the
   cost, a load, falls on generic code alone.
2. **A closure's code takes the closure's address first.** After the
   hidden result address, as a method's receiver comes, then the
   parameters. A `Fn` or `FnMut` closure's value is never written by
   its code (a change goes through the pointer it keeps), so the
   caller passes the value's place, with no copy; a `FnOnce` closure is
   used up by the call, so its code may move out of it.
3. **A closure's type carries the type arguments of the function it is
   written in.** `Ty::Closure(id, args)`, the function's own parameters
   in its body and the instance's types once instanced, so one closure
   in a generic function is a type per instance, with a layout and code
   of its own, and a function given two of them is made twice. The
   other shape, the arguments kept aside by lowering, would make two
   instances of the function share one closure type whose captures
   differ in size.
4. **Calls through closures are direct.** The function a closure is
   given to is instanced per closure type (as for any type argument),
   so a call of the closure calls its code by name; a function passed
   as one is a value of size 0 whose type names it, and the call is a
   call of that function. Nothing is boxed and nothing is called
   through a pointer, as the language design asks.
5. **A closure's code is named after the function it is in, then `.$c`
   and its number.** No function's symbol followed by `$` begins it, so
   inlining that function, which renames what begins so, leaves a call
   of the closure as it is.
6. **An `Order` does not reach a closure.** A closure's code is one per
   closure type, not per value of the enclosing function's `Order`
   parameters (section 22), and a call through an `Fn` bound passes a
   value, so an `Order` parameter used as a constant inside a closure,
   and a function with an `Order` parameter passed as a closure, are
   refused, naming what to write instead.

### 2026-12-21 · Tryst stage 3, part 1: iteration as built

How section 25 of docs/tryst.md is built, where the section leaves it
to the builder.

1. **A `for` over a slice holds its borrow until the loop ends.** The
   loop's variable is a projection of the slice, as a `let` view is,
   but a projection is live only to its holder's last use, and the
   section says the borrow is the whole loop's: `for inout d in v {
   v.len(); }` uses no `d` and must still be refused. So the borrow is
   ended where the loop ends, as a call's argument's borrow is at the
   call, and a use of the slice anywhere in the loop meets it.
2. **A slice's methods are inherent impls on `[T]`, in the prelude
   only.** The section shows `impl[T: Copy] [T] { fn copied .. }` as
   the prelude's, so the prelude may write one, and a program may not:
   an impl belongs with its type, and `[T]` is the language's. A trait
   implemented for `[T]` would have done the same with less in the
   resolver, but would put a trait's name in programs' errors and let
   `Trait::position(v, f)` be written.
3. **A method's name may be a register's.** Section 2 bars register
   names so that no symbol is a register; a method's symbol is under
   its type's, so the bar does not need to reach it, and `Sum`'s
   method is named `zero`, as the section has it.
4. **`Map` carries its closure's result as a type parameter.** An
   impl's parameters are bound by matching its type, and `B` in `F:
   FnMut(I::Item) -> B` would otherwise be bound by nothing. Inferring
   it from the closure's signature when the impl is matched was the
   other way; the parameter costs nothing, since the type is never
   written by a program.
5. **`a..b` is the prelude's `Range` only as a method's receiver.** A
   `for` over `a..b` still counts a `Word` with no iterator made, and a
   range stays out of other places (section 4).
6. **A `for` over an iterator records its `next` as the loop's call.**
   The checker types the call under the loop's own id, as a method
   call's is, so instancing and lowering find it as any call; each
   round moves `Some`'s payload into the variable.

### 2026-12-21 · Tryst stage 3, part 1: the server section as built

How section 28 of docs/tryst.md is built, where it leaves the way open.

1. **One prefix rule, in one place.** `Typed::own` spells a symbol the
   program defines: `PREFIX$` before it in a section, as written
   otherwise. Functions, methods, trait instances, statics, closures,
   the `DWord` division helpers and the data labels all go through it,
   so a crate's symbol is `fs$tryfs$..` and `tryst$ddiv` is
   `fs$tryst$ddiv`. A pass over the finished text would have been
   shorter and would have guessed at which names were the host's.
2. **The host provides `tryst_panic`.** The start code's three symbols
   stay the start code's, and a section calls only `tryst_panic` of
   them, as an `extern` name left as written. Emitting a copy under the
   prefix would have two panics that print differently, and a host
   already has a console.
3. **A static of zeros is data in a section.** A program reserves it in
   the memory map the start code reads; a section has no map, so it
   stores a `.zero` of the static's size (a word first, where the
   static is word-aligned, since a tryte directive binds its label at the
   low tryte and a word is named by its centre). A big zero static is
   therefore as many trytes in the host's image as it has, which is the
   host's to size.
4. **A section's entries are the root's `pub fn`s, nothing else.** In a
   program every function that is not generic is code, and `main` is
   needed; a section needs no `main`, keeps the root's `pub fn`s and
   what they call, and emits no method or other function that no entry
   reaches. An entry cannot be generic (the host links to its symbol,
   and a generic body has none until it is instanced), so a generic
   root `pub fn` is an error rather than a quiet omission, and a
   section with no entry at all is one too: the command has no warnings
   channel a host's build would read. The prefix `tryst` is refused as
   a crate's name is.
5. **`extern static` is a `static mut` without data.** It parses to a
   static whose initialiser is absent and which is mutable, so `unsafe`
   and the place rules are the ones `static mut` has; the checker
   refuses a struct, enum or tuple (the host lays out what the program
   cannot see), and two declarations of one name must agree.
6. **`-S` is a flag with rules, not a new default.** The command wrote
   assembly to standard output or a file that is not `.dti` before;
   that stays. `-S` states it, is refused with a `.dti` output, and
   `--section` needs it and does not go with `--test`.

### 2026-12-22 · Tryst stage 3, part 1, built

Part 1 (closures, iteration, borrow-holding types, crates, the server
section) is in `docs/tryst.md` 0.5 and `docs/abi.md` 0.4, and
`rust/tryst/tests/doc_examples.rs` compiles and runs every complete
program of sections 24 to 26 for the value its text works out, so the
document cannot drift from the compiler unseen. What was decided while
building it, where the design left it open, is below; the entries above
hold the rest (a closure's layout and calls, abi.md 2.6; the slice
impls kept to the prelude, and a method named for a register, in the
iteration entry; the copy capture is in the design entry's decision 4,
and the section's refusals in the section entry).

1. **A slice held in a field is read-only.** A struct field's type is
   `[T]` and does not say whether the view it came from may be written,
   and a `let` parameter's view must not be. So `w.rows[0] = 5` and
   `clear(inout w.rows)` are refused, and the struct's other fields
   change as any field does.
2. **A crate's name must mean one thing.** It begins its symbols and
   becomes a path root, so the names that already mean something are
   refused where the name enters, at `--crate`, naming `--crate` as the
   place: `tryst` (begins the compiler's own labels, so a crate's
   `entry` would meet `tryst$entry`), the prelude's and the built-in
   names (a `use` and a path would otherwise disagree on `Option`), `_`
   and register names (the rule section 2 gives every name), and
   `Self` (inside an impl it names the type, so `use Self::s` and
   `Self::s()` would reach different things).
3. **A crate's code is only what is called, and its tests are its own.**
   As the prelude's functions are code only where called, so are a
   crate's, which keeps a large crate from filling every image that
   uses one function of it. A crate's `#[test]`s run only when it is
   itself the program compiled, since a program's `--test` is a test of
   that program. An `impl` with no trait stands in its type's own crate,
   which is coherence (section 14) with the crate as the unit: a crate
   cannot add methods to another's type.
4. **A named function whose `let` parameter is `Copy` meets a `sink`
   bound.** The bound hands the callee its argument by value, and for a
   `Copy` type a `let` parameter is passed as a copy (section 24), so
   the function does what the bound asks.
5. **The `inout self` adapters need a named place.** A method that
   takes `inout self`, an iterator's `next` for one, changes the value
   it is called on, so a temporary has nowhere to keep the change. The
   call is refused saying to bind the value with `let mut` first,
   instead of changing a copy that is then dropped.

### 2026-12-22 · Tryst: a crate's statics only where code uses them

`docs/tryst.md` goes to 0.5.1. The rule for functions (code only where
called) now holds for the statics of the prelude and of crates too: one is
data, or a reserved address in a normal build, only if emitted code takes
its address (`lower/place.rs` records it in the module, inlined copies
included, so the set comes from lowering and not from reading assembly
text). A program's own statics are emitted as before.

Why: a section holds a static of zeros as its own `.zero` data, because the
host owns the memory map. trylobite's file server links the tryfs crate,
whose in-memory model holds test disks of about 130M trytes, which the
server never touches; emitted whole, the section did not fit an address
space. A crate's test model must not cost a server that links the crate.
The rule applies to every output, so a normal build's reserved map shrinks
as well. An `extern static` is the host's and was never data here.

### 2026-12-22 · Tryst copies small functions by a better rule: panics are cold

trylobite's file server in Tryst took 30 to 46% more steps than its Rust
original on its benchmark, and most of the gap was calls: the chain that
reads a word of a tree node (`node.size`, `klen`, `Store.word`, the
window's `base`) stayed several calls deep, where LLVM inlines it. The
old rule copied a function into its callers only if it called nothing
and had at most 4 instructions besides copies, counted on the code as
lowered: a bounds check calls `tryst_panic` on its failing side, so no
function with one was ever copied, and folding nothing first left most
helpers just over 4. Tryst has no inline attribute, and the owner chose
not to add one: the compiler decides.

The rule now (`lower.rs`, `alloc::inline_candidate`):

1. **A panic is a call that never returns** (`callnr` in the back end's
   IR, which it writes as `call`; docs/tryst.md section 9 says
   `tryst_panic` never returns). Nothing is live after it, so it neither
   keeps values in saved registers nor makes a function keep `ra`: a
   function whose only calls are panics is a leaf with no frame, and may
   be copied. What refuses a copy (`alloc::inline_candidate`): a `call`,
   inline `asm`, frame slots or parameters on the stack. A system call
   (`sys`), a call through a register (`callr`) and a helper call
   (`hcall`) return too but do not refuse one: none needs `ra` kept or a
   frame, and the copy keeps the argument registers it sets, so it is
   correct, as the old rule's copies were.
2. **Cost is counted on the paths that return, after the clean-up the
   back end does first** (values reused, dead code gone; folding too,
   once the back end folds): the instructions other than copies in
   blocks reached from the entry that reach the return. A bounds check
   costs its compare and branch, not its panic.
3. **Cold blocks go after the return.** A block that control only jumps
   to and that ends in a call that never returns is placed after the
   epilogue (`alloc::finish`), so the code that returns falls through
   instead of jumping over the panics, and blocks of the same code are
   kept once: each copy of a checked function brings its own panic
   stub, which would otherwise repeat in the caller. A block a `br3`
   targets stays where it is, since `br3` reaches 3,280 words (isa.md
   7.10) and lowering placed the arm within them. Tidying now sees
   the return as a label at the end, so a jump to it from the line
   before goes, which also drops a `j f$ret` before `f$ret:` that
   `detrytus ll` left (MEASURED: 7 in trylobite's kernel, 34 in its Rust
   file server, nothing else changed in either).
4. **The limit is 24 (40 from the next entry, where costs are counted
   after folding), and a function with one call is copied whatever its
   size**, as tc does (`emit::call_sites` counts the calls mono
   records; a root, which the host, the start code or the test runner
   may call, counts as more than one).
5. **An instance that no written-out code names is left out**
   (`emit::named`), so a function every caller copied costs no code, as
   in Trice. A note stands where it would have been (`# fn NAME,
   FILE:LINE: copied into every caller, as SYMBOL`), so a reader of the
   assembly, or a test of a symbol's name, can still find it. A
   program's own functions, entries and tests are roots and stay, as
   before: docs/tryst.md says a program's functions are code whether
   called or not.
6. **A function's first call gives a copy its arguments in new virtual
   registers** (`alloc::inline`, shared with tc). The copy reads its
   parameters through registers of its own where the caller set the
   argument registers in straight-line code before the call, since fixed
   registers do not coalesce; but a function's first call found its own
   parameters' copies at its entry reading `a0`.. first, and left the
   copy moving values through the argument registers. Now the last write
   before the call starts the new register, if it does not read the
   same register. Where the old rule applied it still does: trylobite's
   four Trice files compile byte for byte as before.

Callees are lowered first (`emit::callees_first`), so a chain is copied
from the bottom up: `base` into `Store.word`, that into `klen`, and so
on, each counted after its own copies. A function that calls itself
keeps a call and is never copied; a recursive pair can copy one into
the other once, which ends there. Frames do not grow from a copy's own
memory, since a function with frame slots or stack parameters is still
refused; what a copy can add is register pressure in its caller. The
stack check of trylobite's `tools/server.py` holds (below).

MEASURED (trylobite 393160d, `FSD_IMPL=tryst make fsbench`, only
`servers/fsd/fsd-tryst.s` rebuilt with each compiler, the kernel and the
Rust servers as cf07c39 builds them; steps net of a boot; instructions
counted in fsd-tryst.s; stack is server.py's deepest chain against its
budget of 29,508 trytes):

| limit | one call | boot | create | ls | lookups | instructions | stack |
|---|---|---:|---:|---:|---:|---:|---:|
| cf07c39 (4, panics refuse) | no | 2,621,322 | 204,319,735 | 219,750,815 | 41,322,757 | 23,903 | 5,877 |
| 4 | no | 2,561,868 | 196,184,574 | 212,393,350 | 40,695,992 | 23,517 | 5,874 |
| 16 | no | 2,057,002 | 162,848,660 | 171,327,799 | 33,524,064 | 24,917 | 5,856 |
| 24 | no | 2,029,629 | 157,754,197 | 166,398,256 | 32,480,194 | 26,145 | 5,853 |
| 40 | no | 2,000,171 | 156,101,579 | 163,932,010 | 31,935,472 | 27,041 | 5,844 |
| 16 | yes | 2,035,429 | 161,960,863 | 170,553,300 | 33,344,514 | 24,811 | 5,856 |
| 24 | yes | 2,027,780 | 157,322,954 | 166,009,041 | 32,402,329 | 26,034 | 5,853 |
| 24, and 6 | yes | 1,946,931 | 151,762,412 | 158,365,746 | 30,901,294 | 25,504 | 5,853 |

The rows but the last are before point 6, with 5. Without 5, limit 24
and no single callers wrote 27,476 instructions. Rust: boot 1,903,415,
create 157,497,468, ls 152,082,611, lookups 28,332,945.

Above 24 the steps fall by under 2% while the code grows by 3%, and
below it the chains of reads are not all copied (16 leaves about 1M
steps of lookups on the table). Copying single callers saves a little
and shrinks the code, since the original goes. Point 6 saves 4.6% of
lookups on its own and 530 instructions.

Tests that named a small function's symbol to check how symbols are
spelled (crates, sections, generic and `Order` instances) read the note
of point 5 too, and those that read an instance's code (the `Order`
suffixes) read it wherever it was copied; `trit_match_is_one_br3` counts
`sign`'s own code, since `main` now holds copies of it.

Rejected: an `#[inline]` attribute (a language change the owner chose
against); counting the cost on the code as lowered (constants and copies
that clean-up removes pushed every helper over any small limit); keeping
a panic stub where the copy put it (a jump over it on every call that
returns, and one stub per copy); copying functions that make `call`s
(the file server's reads need none once copies go bottom up, and a
call kept in a copy makes the caller's values live across it).

### 2026-12-22 · The back end folds constants

Tryst's lowering writes constants as `li` and arithmetic on registers,
and copies of small functions (the entry before) bring their callers'
constant arguments into their bounds checks and offsets. The back end,
which Trice and `detrytus ll` share, used none of it: trylobite's file
server in Tryst had 749 `addi r, r, 0`, 516 `mul` (most by 3^k, a
word's or a tryte's stride), and 66 branches of a register against
itself (a slice of a whole array checked against its own length).

`alloc::fold` (`rust/tc/src/alloc/fold.rs`) runs with `reuse` as
`finish` begins (`alloc::clean`), and before an inline candidate's cost
is counted, so that cost is the folded one. On virtual registers written
once, the same values `reuse` reads copies through, and only where the
write comes before every read in line order (one read first is a loop's
next turn reading the last turn's value, which a register a fold reads
instead may no longer hold; no code generator makes one today, and the
guard costs a fold rather than a wrong value if one ever does):

- arithmetic on constants is a constant (`add`, `sub`, `mul`, `addi`,
  `neg`), wrapped as the machine wraps it (isa.md 7.1);
- an `add` or `sub` of a constant is an `addi` if it fits an
  immediate, of 0 a copy, and `addi r, s, 0` and `shi r, s, 0` copies;
- a `mul` by 0 is 0, by 1 a copy, by 3^k `shi` (isa.md 7.3: `wrap(rs *
  3^k)`, the low word `mul` gives; `pow3_exponent`, which `detrytus ll`
  already used, moved to `alloc`);
- a chain of `addi` is one, and a load's or store's offset takes the
  `addi` that made its base, while the sum fits 16 trits;
- a branch on constants, or on one register against itself, is decided:
  a jump if taken, gone if not; a compare with a constant 0 is the
  branch on the other register (`beqz` and the rest).

Nothing that traps is folded: no division or remainder (a zero divisor
traps), no load or store taken away, and `add`, `sub`, `mul` and the
shifts never trap. A test build's overflow checks (docs/tryst.md
section 21) are instructions of their own and fold by the same rules,
so a check on constants is decided as the machine would decide it.

MEASURED (as the entry before; steps net of a boot):

| | boot | create | ls | lookups | instructions | stack |
|---|---:|---:|---:|---:|---:|---:|
| inlining, limit 24 | 1,946,931 | 151,762,412 | 158,365,746 | 30,901,294 | 25,504 | 5,853 |
| and folding, limit 24 | 1,724,796 | 137,764,808 | 143,223,613 | 28,320,181 | 23,734 | 5,844 |
| limit 12 | 1,747,611 | 142,282,740 | 147,216,785 | 28,925,338 | 22,453 | 5,853 |
| limit 16 | 1,743,862 | 139,434,007 | 145,343,313 | 28,806,541 | 23,329 | 5,847 |
| limit 32 | 1,724,582 | 137,717,003 | 143,113,707 | 28,292,190 | 23,846 | 5,838 |
| limit 40 (chosen) | 1,723,079 | 136,832,673 | 141,488,409 | 27,969,031 | 23,934 | 5,838 |
| limit 64 | 1,721,814 | 136,435,858 | 140,988,549 | 27,969,031 | 24,874 | 5,838 |

Rust: boot 1,903,415, create 157,497,468, ls 152,082,611, lookups
28,332,945. With folding counted, a function's cost is smaller, so the
limit was measured again: 40 takes 1.2% more off lookups and ls than 24
for 0.8% more code, and 64 adds 4% more code for under 0.4%. The
limit is 40.

The same back end's other users: trylobite's kernel (`detrytus ll`)
has 16,769 instructions for 16,886, its Rust file server 24,773 for
25,008, and its Trice programs change where a constant was added or
stored through an address (`st t1, 13(t0)` for an `addi` and a store).
One golden changed (`link.toml`, `li t0, 22` and an `add` into
`addi a0, a0, 22`); three `ll` tests that pin steps of a loop of 1,000
turns are 1,000 lower, each from one `li 1; add` folded into an `addi`.

Not done: folding a chain of `addi` whose base is written more than
once, since a write between the two would change it and the IR does not
say where one is.

### 2026-12-22 · Tryst fills a repeat of zeros or of trytes with `tfill`

`[0; N]` was a store an element up to 8 elements, and a loop of a
store, two `addi` and a branch an element above that: the file
server's arrays of zeros, from 8 to 244 elements, cost four steps an
element each time one was made. `tfill` (isa.md 7.14) stores one
tryte over a run in a step a page, and every tryte of a zero is 0, so a repeat whose
element is the literal 0, of any scalar type, or whose element is one
tryte wide, of any value, is now `addi`, `li` and `tfill`
(`aggregate::fill`). `tfill` counts trytes: an array of words starts a
tryte below its address (abi.md 1.2) and covers its size in trytes,
padding included, which no value reads.

A block operation's three registers must differ (isa.md 7.14), and a
fill's tryte and count can be one constant (`[32; 32]`): `reuse` makes
the count a copy of the tryte, and the copy's sides did not interfere,
so coalescing gave both one register, which the assembler refuses. The
back end's interference graph (`alloc::graph`) now joins every two
registers of a `tmove` or `tfill`, for Trice and `detrytus ll` too.

From 3 elements up (`TFILL_MIN`): three instructions against a store
an element and the constant's `li`. Other values, and repeats of
aggregates, are as they were.

MEASURED (as the two entries before; steps net of a boot):

| | boot | create | ls | lookups | instructions | stack |
|---|---:|---:|---:|---:|---:|---:|
| folding, limit 40 | 1,723,079 | 136,832,673 | 141,488,409 | 27,969,031 | 23,934 | 5,838 |
| `tfill` from 3 | 1,691,804 | 131,989,443 | 134,488,845 | 25,757,636 | 23,712 | 5,838 |
| `tfill` from 2 | 1,691,804 | 131,989,443 | 134,488,845 | 25,757,636 | 23,712 | 5,838 |
| `tfill` from 9 (loops only) | 1,691,914 | 132,070,254 | 134,548,891 | 25,757,636 | 23,762 | 5,838 |

Rust: boot 1,903,415, create 157,497,468, ls 152,082,611, lookups
28,332,945; the Tryst file server now takes fewer steps on each.
Almost all of it is the loops; from 3 adds a little and shortens the
code. At 2 a `tfill` and two stores cost the same, and
the file server has none that matter.

### 2026-12-22 · Tryst: debug asserts, run with `--checks` and in tests

`docs/tryst.md` goes to 0.5.2. `debug_assert(c)` and
`debug_assert_eq(a, b)` are `assert` and `assert_eq`, operands and
messages alike, run only in a build with `--checks` and in every test
image. Every other build holds nothing of them: no code, no data, no
steps.

Why: some checks cost too much to make on every call of a guest that
ships. A file system's count invariants, checked after each call that
changed the counts, cost about 11,000 steps a call in trylobite's file
server and had to be deleted. Such checks must still run in its tests
and in a build of the server with its checks on, which CI can run;
`--checks` goes with `--section`, which is how that server is built.

Decisions:

1. **Built in, as `assert` is.** The two names are built-in values
   (`resolve::built_in`), checked by the checker's `builtin` as `assert`
   and `assert_eq` are, and lowered by the same code. A prelude function
   could not leave its argument unevaluated. Like every built-in name,
   neither may be declared as an item; a local of the name hides it.
2. **Checked in every build.** Names, types, moves and exclusivity see
   them in every build, so an error in one is refused with checks off,
   and a check cannot rot in the builds that skip it.
3. **Taken out after the checks, before lowering** (`strip.rs`): each
   call becomes `()`, its type already. Lowering reads the body in
   several passes, each of which an assert would reach: which instances
   exist and how many calls each has (which picks the ones copied into
   their callers), which locals need a home in the frame (an `inout` in
   a condition), which closures have code, which statics are reached.
   One rewrite keeps all of them from seeing the asserts; a skip in
   lowering would have to be repeated in each, and one forgotten would
   leave a trace. A call is matched by what it resolves to, not by its
   name, so a local closure named `debug_assert` is still called.
4. **`checks` in `Options`**, beside `tests` and `section`, so the
   library and the command share one switch; a test image sets it
   itself. `--checks` with `--test` is allowed and changes nothing.
5. **Nothing else.** `--checks` does not trap overflow, which only a
   test image does (section 21): that would change what arithmetic
   computes in a build that ships its checks, a separate choice.
6. **Operands that may not run.** The move check reads a debug assert as
   a branch that may be skipped (`flow/lower.rs`), in every build. Read
   as code that always runs, an assignment inside one counted as made
   after it, so a build without checks read memory the stripped code
   would have written: `let p: H; debug_assert({ p = H { .. }; true });
   p.s[n]` read past a slice no one had made, in safe code. Now that read
   is refused, a move inside one is a maybe-move, and a panic inside one
   does not end the path. The exclusivity check reads the same graph.

A closure written in a debug assert keeps its number when stripped, so
the closures after it have the same symbols with checks and without.

Tests: `rust/tryst/tests/debug_assert.rs` (a failing one panics with
checks and in a test image, and is run past without; the assembly
without checks is the same text as the program without the lines,
including an assert in every place an expression goes; an error inside
one is refused without checks; a side effect in the condition happens
only with checks; a section runs them with `--checks`), and three
cases in `rust/cli/tests/golden/tryst.toml`. Each was seen to fail with
the strip turned off, made unconditional, matched by name, moved before
the move check, or with a part of the walk skipped.

### 2026-12-22 · The boot ROM asks first: a `boot>` prompt

Eelco wanted the feel of an OpenBSD or Sun machine on a serial console,
and a firmware prompt is most of that for little machinery. The ROM now
stops at `boot> `, modelled on OpenBSD's boot loader rather than
OpenBoot's `ok`, boots by itself after five seconds, and knows `boot`,
`machine`, `help` and `halt` (platform.md, Booting from a disk).

- **It asks only when someone is there, by two registers that existed.**
  The console has a size and has no input waiting. `--input` always has
  something waiting (its text, or the closed console behind it), so the
  ROM never reads a character meant for the image and scripted runs print
  what they did. A pipe has no size, so a container's `--live` console
  boots at once. Rejected: a flag or a register that says "interactive",
  which would be a second way to say what these two already do.
- **It polls, asleep.** `wrs` with a deadline 20,000 ticks away, on a
  reservation of its own that an `sc` then ends, so waiting costs the
  host 50 wake-ups a second and the interrupt controller, `ie` and the
  reservation are as reset left them when the image starts. Enabling the
  console's interrupt would wake it at once, and leave more to put back.
- **The five seconds are the monotonic clock's.** Counted in `time` they
  took 6.9 at a terminal (measured): a live console never moves `time`
  past the deadline waited for, so what the host overslept on each of
  250 waits was lost. With `--clock` the monotonic clock is `time`, so a
  live run with it still takes about seven.
- **Enter is a newline, and the host sees to it.** A live console now sets
  `icrnl` on its terminal along with the other flags, which it had relied
  on without asking. The ROM taking a carriage return as Enter too was
  tried: a line ending in CR LF was then two, so `help` also booted.
- **A failed boot asks again** when it had asked before, as OpenBSD's
  does. Unattended it still powers off with status 1. A console that
  closes at the prompt counts as unattended from then on, since asking
  again would find it closed for ever.
- **No `ls`, no naming a kernel.** A disk has one boot record, and a
  filesystem reader in the ROM would tie it to trylobite's format.
- **`boot -s` was left for later** (the next entry).

MEASURED: the ROM takes 1,261 of the 9,842 trytes from address 0 to the
end of the boot page (371 before).

### 2026-12-22 · `boot -s`: the ROM tells the image how to boot

`boot -s` at the prompt starts the image with `a2` = 1, for single-user;
every other boot leaves `a2` 0 (platform.md, Booting from a disk).

- **`a2`, not `a0`.** trylobite's firmware takes a nonzero `a0` for the
  address to enter the kernel at, and passes the hart's number in `a1`.
- **No version to check.** No ROM before this one used `a2`, so it was
  always 0 there, as it is for a program loaded at address 0. A new image
  on an old ROM, or an old image on this one, boots as usual.
- **One number, not a command line.** One flag has a use. A string would
  need a place in RAM that the image does not load over, and a parser on
  both sides. Values other than 0 and 1 are reserved.
- **A failed `boot -s` is over.** The ROM puts `a2` back to 0 before it
  asks again, so the next plain `boot` is one.

### 2026-12-22 · Tryst: five compiler faults, and what their fixes chose

Five faults found in review and in porting trylobite's servers (#211,
#212, #213, #215, #217), fixed one a commit. What was not obvious:

1. **A value of no size has the address 0** (#217). It gets no frame
   slot, so an address from `s0` assumed a frame pointer that a function
   with no other slot never set up. Nothing is read or written through
   it, and abi.md 1.1 lets an empty slice have any address. Rejected:
   setting up a frame whenever such an address is taken, which costs a
   frame and still gives an address that depends on the caller.
2. **Immediates out of reach are legalised in the back end** (#213):
   `alloc::legalise` builds an offset or an `addi` immediate past 16
   trits in a register, before folding and again after spills, and a
   frame past the reach moves `sp` by a register and reaches its saves
   through `t0`. One pass covers every place Tryst makes an offset (a
   constant index, a field, a slot or a spill far down a big frame) and
   Trice and `detrytus ll` with it. Rejected: a check at each of Tryst's
   emitting sites, about fifteen, which the frame code would still have
   needed beside it.
3. **A held borrow clashes only once its holder takes it** (#215). A use
   of a borrow-holding local keeps all it ever holds live, and liveness
   runs backward, so a use before the view was made stretched the view
   to the function's start. The exclusivity check now also runs forward
   (the held borrows made on some path to each point) and checks a held
   borrow only where it is both live and made. A holder that takes a
   view in an inner block is refused already, by the rule that keeps
   such a value in its block, so a view taken on only some of the paths
   to a write does not arise today; the forward set is a may-set all the
   same, joined over every path.
4. **Exhaustiveness types fields as layouts do** (#212):
   `Typed::field_types`, which normalises projections. A projection of
   a type parameter stays as it is and needs a wildcard.
5. **A call's result address is made after its arguments, and a
   match's last arm has no way on to its end** (#211). A chain of
   `x.checked_add(1).unwrap()` compiled in quadratic time because every
   link's values were live across the whole chain: each `Option`'s
   address was made before its receiver, the rest of the chain, and
   each `unwrap`'s result was live from the function's start, since a
   failed test of the match's last arm (a tag that is neither variant)
   fell through to the match's end with no result. Both are needed: with
   either alone the chain stays quadratic (MEASURED, a debug build, 400
   links: 13.4 s with the address moved only, 10.8 s with the match
   fixed only, 1.1 s with both; 35 s before, on a loaded machine). The failed test now jumps to a
   panic, `no arm matched`, a cold block kept once a function and made
   only where the last arm's test can fail. Exhaustiveness rules it out,
   so it costs no step; were exhaustiveness ever wrong, the program
   would stop with a message rather than run on with whatever a register
   held. Rejected: giving the result a made-up value on that path, which
   would hide such a fault; and leaving out the last arm's tests, which
   would save a branch a match but is a larger change to how every
   match is lowered.

### 2026-12-23 · Tryst stage 3, part 2: `Drop`, the heap and text (abi.md 0.5)

abi.md goes to 0.5 with section 2.7, how a value is dropped, and
`tryst_brk` and `tryst_write` in section 3. Nothing it said before
changes. A program that uses none of this compiles to the same assembly.

1. **The move check says what is dropped, and lowering writes it down.**
   What is live at a scope's end is what the move check already works
   out, so it lists the drops and lowering decides nothing. A second
   answer in lowering would have to agree with the first on every path.
2. **A flag is for a part, not for a local**, and only for a part moved
   on some paths. Refused rather than built: a name an or-pattern binds
   in different fields of one value that needs dropping, since which
   part is left would then depend on the arm's alternative.
3. **The allocator ships with the compiler.** The design had the
   standard library supply `alloc`. A crate's functions carry its
   prefix, so it cannot define that symbol; one that asks its target
   only for more memory needs no way to. The bare machine and a guest
   run the same one.
4. **A block has a tryte to spare.** A word-aligned value's address is
   its first word's middle tryte, so a block's bounds in words and in
   trytes differ by one.
5. **`v[i]` is a place for the library's types alone**, known by item.
   A `Vec`'s pointer and length are read after the index is worked out,
   since the index may grow the `Vec` through a pointer. `*b` is a place
   only where `b` is: a view of a temporary box would outlive it.
6. **An operand kept by address is held while later ones run.** On an
   array `f(a[i], change(inout a))` saw the change; on a `Vec` that grew
   it would read freed memory. It is refused on both.
7. **What is not `pub` in the library is hidden from programs.** The
   heap's functions would otherwise be names every program has, and
   could hide a mistyped one.
8. **A sort moves every value once a pass, whatever the comparison
   says.** A comparison that contradicts itself gives a bad order and
   loses nothing. It takes a block as large as the slice; a sort in
   place that is stable is slower or much longer.
9. **A form records its calls.** The checker settles each call that
   `print` and the others make, and the instances and lowering read that
   one list. Turning a form into syntax before the check would need the
   values' types, which decide the calls: a `[Tryte]` cannot implement
   `Show`, since a slice cannot be a type argument.
10. **A print's buffer is never cut inside a character** of two trytes:
    the bare machine's console takes each write as text.
11. **A program's trait hides the library's by a method's name too.**
    `n.show()` finds the program's own trait first, whatever it is
    called, and the library's calls find the library's. Otherwise every
    trait the library gains could make a call in a working program
    ambiguous.
12. **One walk says what a value views.** There were two, and the shorter
    gave up at anything that is no place, so a part of a call's result
    was not borrowed. That read a changed value before the heap and
    reads freed memory with it. A block's value may not view a temporary
    of the block that needs dropping; one that does not (an array) has
    the function's frame, and stays allowed.
    A view that ends with its block stands for what it views from there
    on, and a view kept after an `if` is not read again: the arm that made
    it read it, and in another arm the place may be moved or not yet set.
    A name that may view a temporary counts as a value of its own, so
    nothing it gives leaves its scope, and `let (x, n) = make()[0];` is
    refused when what `make` gives is dropped.
13. **A build without checks asks what is dropped twice**, before and
    after its debug asserts are taken out: what one would have moved is
    still there. Refusing moves in a debug assert was the other choice.
14. **A view returned from `inout` is of nothing read-only.** The
    caller may write through it, and the field's type does not say that
    what it views may be written: a method could change an immutable
    `let`. Making such a result read-only for the caller would need the
    signature to say so.
    One walk answers whose a view is and whether it is read-only, since a
    second one that followed fewer ways let some through. A type parameter
    counts as holding a slice; a `Vec[T]` does not, since a collection
    holds no borrow.
15. **A part of what a slice views is used where it is**, by the borrow
    check and by lowering alike, which share the rule (`storage`). When
    lowering copied it, a view the check took to be of the caller's data
    was of the function's own frame. A name a pattern gives a `Copy`
    aggregate is its address too, so it borrows the part: before, a
    changed value was read through it. It is still the function's own
    value, so a view of it is not returned.
16. **A block moves its value out whatever uses it.** That a use only
    reads the value says nothing of where it came from: a capture was
    dropped by the closure and by its maker, and an element by the block
    and by its array. So the check that nothing moves out of an element
    is made where a block, a branch or an arm ends, not at each use.

### 2026-12-23 · `run --strict-fence-i`: a stale word stays stale until the fence

For trylobite#278: the default rounds run shows every store to code at
once, so a kernel that forgets `fence.i` passes. Under the flag a hart
keeps each word it decoded until its own `fence.i` (or the decode
cache's cap), whatever wrote over it. A word it never decoded is read
from RAM, so the rule shows only what a hart really cached.

- **The JIT is refused** (`--no-jit` is required, not implied). The
  rounds JIT has one lookaside shared by all harts and ignores a hart's
  `fence.i`, so a compiled run would show the new word to a hart that
  has not fenced. Turning it off quietly would let a run without the JIT
  be taken for one with it.
- **`--threads` is refused.** The host's schedule decides when a stale
  word shows, so there is no deterministic test to make.
- **Deferred: one JIT per hart.** It would let a strict run compile, at
  the price of a store of compiled code for each hart. Not built until a
  run is too slow without it.
- `debug` does not take the flag.
- **Measured: the default path costs nothing measurable.** trylobite's
  `make benchmark` (0bcf694), rounds mode, laptop, detrytus 183b8ea
  (base) against 7a67246: both 145,047,183 steps. Host instructions
  (`/usr/bin/time -l`), six runs each, alternated on one disk: medians
  594.4M base, 595.1M branch (+0.1%, inside the runs' spread of
  590M to 598M, one base run at 637M).

### 2026-12-24 · A RESET register on the block and network devices

Nothing could tell a device to let go of a driver's memory. trylobite's
network server nearly always has a receive buffer given, so when it was
killed the next frame went into a page the kernel had freed: it
overwrote a free-list link, and the kernel panicked (MEASURED, 1 and 3
harts). A server started again had its first buffer ignored. The disk
has the same gap, but its damage was never reproduced. The design, with
what was measured, is
`docs/superpowers/specs/2026-12-24-device-reset-design.md`; Eelco
approved it with both points below that it left to the owner.

- **One register, at one offset, on every device that writes RAM.** A
  kernel resets a dead driver's device without knowing its commands.
  Rejected: an RX_COMMAND value that withdraws the buffer, which leaves
  the kernel to learn each device's protocol and to wait for the disk
  under its lock; and a reset per source in the interrupt controller,
  which would have to reach into other devices.
- **A disk write in flight is dropped** (Eelco), as a crash at that
  moment would. A driver that answers only when its command finishes has
  told nobody that the write succeeded.
- **Frames waiting in the device are dropped** (Eelco), up to the nine
  that fit: they were meant for the driver that died.
- **A read of RESET shows the earlier commands done**, which puts the
  reset under isa.md 5.5's existing rule for devices. The ISA does not
  change.
- **`NET_VERSION` is 2.** On an older machine the store is ignored and
  RESET still reads 0, so only the version tells.
- **A reset keeps `announces`** (net.rs), which is the emulator's: it is
  asked for once, before the run, so losing it would leave a live run
  that waits planning looks at the link on a schedule.
- **The parallel network test takes its frames from a link of its own.** A frame
  a hart sent itself had always come back before the reset: in a debug
  build the host's work for a send takes longer than its latency, so the
  buffer was never still given. The test counts both sides, and that
  count is what showed it.

### 2026-12-24 · A Linux binary of each push to `main`

`cargo install` was the only way to get the command (2026-11-20), with
prebuilt binaries left for later. trylobite's CI now makes the case for
them: it moved its pin 23 times in 14 days, and after each move every
job built detrytus again, 100 to 136 s each (MEASURED on one run). Seven
jobs that built one commit also got seven different binaries, and what
trylobite caches is kept per binary. So `publish.yml` builds one, signs
it and puts it in the prerelease `ci-builds`.

- **One release for all of them**, a file per push, named by the commit it
  left on `main`; commits before it in the same push get none. A release per
  commit would bury any real one. A release holds at most 1000 files and
  `main` had 79 commits in 14 days, so files older than 90 days (some
  500 at that rate) are deleted; an older commit is built from source.
- **It does not wait for the tests**, which take about 8 minutes, when a
  pin may follow its commit within a minute. A binary says "built from
  this commit", never "good".
- **Signed with GitHub's attestation**, which names the commit and this
  workflow, so that a user can check a file against the commit it asked
  for: `gh attestation verify FILE --repo sgaduuw/detrytus
  --signer-workflow sgaduuw/detrytus/.github/workflows/publish.yml
  --source-digest COMMIT`.
- **A workflow of its own**, not a job in `ci.yml`: only it may write to
  the repository, and the signature names a file that does one thing.
- **Built in one job, signed and uploaded in another.** A step in a job
  that may sign can ask for a signature, and the build runs its
  dependencies' code. What such code can still do is what it can do to
  any build: change the binary itself.
- **x86-64 Linux only**, which is what trylobite's CI runs on.
  `cargo install` stays the way to install it anywhere else.

### 2026-12-24 · Tryst stage 4, part 1: what a kernel needs (abi.md 0.6)

Stage 4 writes trylobite's kernel in Tryst. The design is
`docs/superpowers/specs/2026-12-24-tryst-stage-4-design.md`; Eelco chose
the first option in each of its four questions.

- **`builtin::csrr(N)`**, and nothing that writes a CSR: a trial of the
  Rust kernel's hottest functions in Tryst read `hartid` and `cycle` and
  wrote none; assembly keeps the writes. `N` is a constant, since the
  instruction holds it, and one that names no CSR is refused with
  `isa::csr_name`, the assembler's own table.
- **Accesses through raw pointers are promised, not changed.** The
  compiler already made each one, once and in order. Written down and
  tested, so that a later optimisation cannot take it away unseen.
  Rejected: a `volatile` form beside `*p`, a second way to write what
  every use so far means.
- **A `Copy` struct of one word is passed as that word.** In the trial,
  `Proc` as a struct cost 0.6% of all the kernel's steps against a bare
  `Word` (151,831,357 against 150,952,197), so a kernel would have been
  written with bare numbers. Only `Word` and raw pointers count: the
  trial asked for no more.
  With the rule the two compile to the same instructions, and the
  kernel takes 151,098,815 steps, 2.6% fewer than in Rust (155,123,003).
  That total moves by 0.15% either way with a `nop` or two in `due`, as
  the timer's ticks land elsewhere, so it is the bare `Word`'s. All
  MEASURED. trylobite's network server is the only one of its programs
  that has such structs: its tests take 9.3% fewer steps (635,710 to
  576,531). Its code is 1.3% smaller (12,144 instructions to 11,988),
  though `Frame.get_n`, which no longer needs memory, is now small
  enough to be copied into its callers (`INLINE_MAX`); without those
  copies it would be 6.8% smaller.
- **That a struct has one field shows in what its callers may write**
  (Eelco): `see(p, change(inout p))` is accepted for one, as for a
  `Word`, so a second field added later can break a caller. Refusing it
  would have been one more exception in the borrow rules.
- **A `match` on many numbers close together is a jump table**, from ten
  tests on, and of at most three words a test. A test is one arm of a
  chain: a constant is one, a range two. MEASURED with every arm as
  likely, table against chain, in steps a call: 3 more at 6 arms, 1 more
  at 8, the same at 9, 1 fewer at 10, 7 fewer at 16 and 61 fewer at 70.
  How far apart the numbers lie changes the table's size and not its
  steps. A `match` on the 70 numbers of trylobite's system calls reaches
  the routine in 15 instructions for the first call and the last, where
  its Rust table takes 24 (COUNTED in the assembly). The bound counts
  what the source writes, not the values it covers: counting those, one
  `0..=1000000000` asked for a table of all of them. Rejected: binary
  search for the sparse ones, which nothing needs yet. Four functions of
  trylobite's programs gained one (`say` for its errors went from 188
  instructions to 141), its servers none.
- **A table stands in the code, straight after its jump**, one line of
  the back end's (`jtab`) with the labels on it, so that whatever reads
  the flow of control reads the table's too. trylobite's stack check
  reads assembly, and finds the table where the jump is.

### 2026-12-26 · `Vec::try_reserve`: asking for memory that may not be there

A Tryst program that found no memory panicked, with no way to ask first.
trylobite's log server has to outlive a machine that is out of memory:
it drops lines and counts them, and init does not start a program again
that ended by itself. Its Rust version uses `Vec::try_reserve`.

- **It gives a `bool`,** as there is one reason to refuse: no memory.
  `false` leaves the `Vec` as it was.
- **It is how a `Vec` grows,** so it asks for what a push would, twice
  what there was at least, and the two cannot differ. A refusal can so
  come while there is memory for `n` and not for twice as many.
- **`capacity` with it:** the server keeps some memory free for what
  cannot fail, so it has to know whether a push would ask for any.
- **`Vec` only.** `Box::new`, `String` and `sort_by` still panic: nothing
  needs more yet.
- **A push that has room makes no call.** MEASURED on 20 rows of 2,000
  pushes and 500 appends: 3,050,193 steps before, 3,502,813 with every
  push calling `try_reserve`, 2,674,325 with the test for room in front
  of it. trylobite's 57 Tryst programs grow from 494,638 to 501,724
  trytes, and one, dhcp, by 3 trytes into a page more.
- **A block grows over what is free after it to the heap's end,** not
  only when it ends the heap itself: else the answer hung on whether
  something above the `Vec` had ever been given and freed.

### 2026-12-27 · ISA 0.19: an entry made valid reaches walks with no fence

One rule, approved by Eelco. A word store that makes valid a
page-table entry whose `V` trit was 0, at any level, reaches every
hart's page walks with no `fence.vm`, and brings the stores before it
along (isa.md 5.5 and 9.7). Every other change to an entry still
needs `fence.vm`, a permission added to a valid leaf among them, since
a translation that succeeded may be cached without it.

Three parts of the rule came from the review of its first draft, and
Eelco approved each:
- **Ordering.** A walk, and the accesses through the translation it
  finds, see the stores before the entry's (isa.md 5.5). Without this
  the letter allowed a walk to follow a new pointer into a table not yet
  cleared, or a thread to read a recycled page's old contents through
  its new entry: under 0.18 the shootdown's own fences gave that order,
  and 0.19 removed the shootdown. A kernel now needs `fence w, w` before
  the entry's store (`fence wi, w` for a page a device filled), or `rl`
  on it, which covers both. Fetch is not covered: a new executable page
  still needs `fence.i` (7.12), as before.
- **Whole words.** Only a single-copy atomic word store counts (such as
  `sw`, `swm`, an AMO, `cas`, an `sc` that succeeds). A tryte store or
  `tmove` could show `V` set before the page number, and an invalid
  entry may hold a kernel's own data.
- **Finitely many misses, not a time.** The progress axiom speaks of
  global memory order, which walks are not in (only the read that sees
  the store, and the walk's reads after it, are placed in it, by the
  ordering part), so the rule says what it can check: only finitely many
  of each hart's walks miss the store, and once a hart's walk has seen
  it, its later walks do too (or see a later store).

**Why.** trylobite splits its kernel lock (its issue #234). A thread
that touches a page another thread of its process has just mapped
walks to that entry, and under 0.18 nothing promised the walk would
see it until the walking hart ran `fence.vm`: the hart faults, and a
kernel that took the fault as real ends the process. The kernel
lock never helped, since it orders nothing for a walk. The
alternative is a shootdown, or `fence.vm` on every fault retry, on
every map. RISC-V met the same problem and added the guarantee as an
optional extension (Svvptc, from memory, not checked); here it is a
base rule, because section 7 keeps one profile, and because it adds no
instruction, only a promise the emulator already kept.

**A fault can still happen** until the store reaches the walker, on the
storing hart too; the kernel retries it as spurious (9.7). The retries
are finite, not bounded in time.

**The emulator already conformed** (TRACED: mmu.rs `translate` and
`walk`, packed.rs `walk_load`, hart.rs's decoded-code window; the
JIT's page slots from their doc comments and the threads test, not
read through). Walks read RAM directly, in parallel mode as an
acquire load of each entry's word, afresh at every walk; the TLB, the cache of checks passed,
the decoded-code window and the JIT's page slots hold only
translations that succeeded. Rounds mode shows the store to the next
walk; parallel mode as soon as the host's memory does
(docs/platform.md's table now says so).

**Tests** (MEASURED, red first against a core whose TLB kept a walk
that faulted, as an entry with no permissions):
conformance/paging/walks.toml, a handler on one hart that makes the
entry valid and returns to the load (one fault, then the word), and
conformance/paging/valid_seen.s, hart 0 making valid the entry hart +1
keeps faulting on: both failed against that core, the second at its
step limit on both RAM layouts, and no other case changed.
rust/cli/tests/threads.rs runs the second under `--threads`, compiled
and interpreted; against that core it ran past its 30 s limit.

The litmus case "MP+fence w,w+page walk+load" has not been seen to fail
(MEASURED: natively on arm64 a Relaxed `walk_load` left both walk cases
at 0 forbidden outcomes). Natively the mutant could show only rarely,
if ever (REASONED: arm64 may reorder the two loads); Miri caught it for
the older walk case, and was not run for this change.

### 2026-12-28 · The back end makes tail calls

A call that the return follows with nothing between is a jump to the
callee (`alloc::tail_calls`, written out by `alloc::finish`): the
function gives back `ra` and its saved registers, raises `sp`, and
jumps, and the callee returns to the function's caller. A function
whose only call is such a one has no frame at all, so trylobite's
kernel wrapper `pub fn lock(self) { unsafe { kptake(self.at) } }` is
now `j kptake` alone (MEASURED, trylobite 65775548's kernel-tryst.s),
where it was six instructions: a frame for `ra`, the `call` and a `ret`.
Where tail calls leave no frame, a jump to the return is a `ret` in place.

**Why not inline instead.** The inliner refuses a body with a `call`
(previous entries), and that stays: the compiler cannot know what a
callee changes, so a copy that keeps a call makes the caller's values
live across it. A tail call needs no such knowledge, since nothing of
the function runs after the callee.

**Where it applies.** Any call in tail position, not only a body that
is one call: the general case cost a few lines more, and the narrow one
missed the join of an `if` whose arms both return a call. Only in a
frame with no frame pointer, which holds nothing but `ra` and saved
registers, so nothing the callee is handed points into what is given back.

**What it changes for readers.** Nothing in the repository, nor
trylobite's `tools/stack.py`, relies on a frame chain through a tail
call (TRACED), and the stack guard (docs/tryst.md section 9) holds as
for any call.

- The debugger's `next` on a tail `j` steps into the callee (`rd` 0 is
  not a call), and stepping out of it lands in the caller's caller.
- The restores are copied at every tail site, so a `br3` arm could
  outgrow its reach; `br3_reach`'s `.assert` catches that at build time.

**Not covered** (MEASURED on the tests' programs): a result that comes
back through another register, as when a join keeps its value in `a1`
(`if n == 0 { acc } else { down(n - 1, acc + 1) }` moves `a0` to `a1`
after the call and back), stays a call. Coalescing chose that
register; changing it is a separate question.

MEASURED (trylobite, built with this toolchain in release, steps from
the probe of its IPC path and `make benchmark`; the reference figures
are the previous toolchain's, eaed8c1, measured by Eelco):

| tree | per call (plain / checked) | per notice | idle rouse | benchmark steps |
|---|---|---|---|---|
| main 515e2746, before | 1,778 / 2,436 | 2,972 / 3,770 | 2,281 / 2,838 | 81,401,275 |
| main 515e2746, after | 1,664 / 2,329 | 2,827 / 3,632 | 2,168 / 2,728 | 79,230,458 |


### 2026-12-31 · Tryst: match guards and `let .. else` (tryst.md 0.8)

The compiler is to be written in Tryst (the stage 5 design), and its
Rust uses both forms throughout. The rules are in sections 5 and 18.

- **A guard can only look.** Its names are read-only views or copies,
  and what is matched is borrowed until it answers, so a false guard
  leaves the value whole for the next arm, with nothing to put back.
  Moving the parts first and back after would need a second state for
  every part, and a guard that leaves by `return` would have to undo it.
- **A guard's names are locals of their own,** a second one for each of
  the arm's (`resolve.rs`). The exclusivity check keeps one view for
  each local and tells from its uses how long it lives, so with one
  local the arm's uses would keep the guard's view of the matched place
  alive, and the arm could not change what it matched.
- **What is matched is borrowed even where the pattern names nothing:**
  in `Some(_) if { o = None; true }` the arm would run for a value that
  is no longer there.
- **`A | B` tries the guard once,** where Rust tries it with each that
  matches. One test and one body for each arm keeps the drops of a
  guard's temporaries in one place; no program needed the other.
- **`if let` as a guard is refused.** It binds by moving, which a guard
  may not do.
- **`let .. else` drops the temporaries before the `else` block,** as
  Rust does and unlike `if let`, whose `else` runs with them alive. The
  block leaves, so what it leaves by must not drop them again.
- **A lone name is a pattern only with an `else`.** `let none = 1;`
  must go on making a local whatever constants a module holds, and with
  an `else` a new local could not fail.

### 2026-12-31 · The heap keeps a list for each small size

The heap had one list by address and took the first block that fits. A
program that keeps many blocks also has many free ones, and each
allocation walked them: over 1,500 for each, when the compiler's own
allocations were replayed (the stage 5 design). A compiler in Tryst
could not run on that.

- **Small is a block of up to 486 trytes, cut from pieces of 4,374.** A
  free one goes on the list of its exact size. Larger ones keep the one
  list by address: size lists for them too took more memory in the
  replay (52 M trytes where this takes 44), and they are few.
- **A free small block serves only its own size until memory runs out.**
  Joining it to its neighbours at each free is the walk this removes.
  When memory does run out, all of them and the rest of the piece are
  joined and the request is tried again, so nothing is refused that the
  old heap would have found room for in the same free memory. From then
  on requests may walk what is free, as they always did before.
- **A small block that grows is moved at once.** What follows it is
  mostly in a small list or in use, and to find out is a walk. A large
  one still grows in place first.
- **Shrinking is the weak spot.** The tail of a block that is shrunk
  serves only its own size, so taking blocks and shrinking them over and
  over uses up memory until all are joined. MEASURED: 60 blocks of up to
  40 trytes, some shrunk at random, took a heap of 13,122 trytes after
  10,000 steps and 91,854 after 80,000; without the shrinking it stayed
  at 4,374. Nothing in the library shrinks a block. A `shrink_to_fit`
  would have to move the block instead.

The replay, run again on trylobite aac9e402 (MEASURED; each growth
counted as a new block, memory never refused):

| Input | Heap, M trytes | Free blocks visited per allocation |
|---|---:|---:|
| the kernel | 10 | 1.0 |
| fsd | 20 | 3.6 |
| tryfs with its tests | 44 | 2.6 |

The heap itself, before and after (MEASURED, steps on the emulator):
20,000 blocks in use, most of up to 120 trytes and one in 200 of up to
3,000.

| | Before | After |
|---|---:|---:|
| making the 20,000 | 7,220,112 | 3,927,400 |
| freeing one and taking another, 20,000 times | 776,893,233 | 6,345,213 |
| ten of them grown from 1 tryte to 4,096 by doubling | 16,830,643 | 118,594 |
| the heap after all that, trytes | 1,600,806 | 1,545,840 |

Near the end of memory it is no worse: the same program ran in 326 pages
of RAM where it had needed 329, and at 326 it took 11,654,769 steps in
all where with room to spare it took 11,018,031 (MEASURED).

trylobite aac9e402, built with each compiler (MEASURED):

| | Before | After |
|---|---:|---:|
| `make benchmark`, steps | 82,101,765 | 82,090,199 |
| `tools/fsbench.py`: create | 144,172,097 | 144,170,461 |
| ls | 147,499,457 | 147,204,543 |
| lookups | 27,756,707 | 27,754,182 |

Its kernel and servers, fsd and ipd among them, use no library heap and
compile to the same assembly, so what moved is the programs. 32 of the
63 on its disk use the heap, and each grew by 873 to 891 trytes of code
and lists.

### 2026-12-31 · Tryst: the map is a sorted `Vec`

`OrdMap[K, V]` is a `Vec` of keys in order beside a `Vec` of values.

- **An index, not a reference.** No reference can be stored or handed
  back, so `find` and `slot` give an index into both slices, and a value
  is changed through `values_mut`. The keys are only ever a view to
  read.
- **A trait of its own, `Key`,** since `Ord` is derived only and no
  `String` has it.
- **What it costs** (MEASURED, 30,000 scattered keys, on the heap with
  lists): 411 steps to put a `Word` in and 274 to find it, 1,256 and
  1,060 for a text of eight letters. Steps do not show the moving, 1,350
  and 2,700 M trytes, which grows with the square of the number of keys:
  the program took 1.4 s where it took 0.2 s with the keys in order, and
  nothing moved. If a use shows it, a tree can go behind the same
  functions, but for `keys`, `values` and `values_mut`, which give
  slices.
- **A set is `OrdMap[K, ()]`.** Rejected: a second type.
- **The text functions are for text only.** The second tryte of a
  character of two can be 32, so a `find` that compared the elements of
  any slice found a space inside U+2692. Rejected: methods on `[T]`.

### 2026-12-31 · Where the interpreter asks for compiled code

Once the JIT declined a pc, the interpreter ran eight steps and asked
again wherever that left it. A pc asked for often enough is compiled,
with up to 256 instructions after it, so each place asked for costs a
compile, and in a long run without a jump (a field multiplication, say)
the places were anywhere: a timer interrupt, or a run that did not fit
in the steps left before one, moved them each time round, until nearly
every instruction of the run had a compile of its own. MEASURED: signing
in to trylobite's `sshd` compiled 3,337 pieces, 3,120 of them in one
page of cryptography, and spent 6.8 s of its 8.4 s there; with
`--no-jit` it took 1.4 s.

Now it asks only where a jump lands or the pc comes to another line of
729 trytes (`accel::asks_again`, for rounds and `--threads` alike), and
right after an instruction the JIT refuses however often it is asked
(`Accelerator::refused`: a `fence` on `TryteRam`, a load from a device).
But for the odd interrupt's return, these are the same places each time
round.

- **Jumps alone** would do for the compiles, but then a slice that
  starts in the middle of a long run interprets it to its end.
- **Without the refusals** a loop whose one jump lands on a `fence` ran
  interpreted for good, where the count of steps had got past it.
- **Waiting eight steps first as well** changed the host's instructions
  by less than 1%, so it went.

`rust/jit/tests/asks.rs` holds the first two, and the lockstep tests the
jumps.

MEASURED 2026-12-31, each side built alike, on a laptop that was also
doing other work, so the host's instructions say more than the times:

| | before | after |
|---|---:|---:|
| `sshd`, two sign-ins and the boot, rounds | 514 G | 76 G |
| the same, `--threads` | 170 G to 183 G | 53 G |
| sort benchmark, rounds | 36.2 G | 31.5 G |
| the same on three harts | 49.1 G | 45.1 G |
| the same, `--threads` | 32.4 G | 27.0 G |
| `sshd` sign-in, `--threads` | 3.4 s to 3.8 s | 1.1 s to 1.3 s |

The steps the benchmark takes in rounds are the same, as they must be.

The cost: under `--threads`, a loop that comes to a device every few
instructions now runs the code between compiled, in pieces too short to
pay. MEASURED on made-up loops, eight times three `addi` and a device
load took 2.6 times as long as interpreted (1.3 before), and with 20
`addi` between it was even. In the runs above it does not show.

### 2026-12-31 · The assembler in Tryst: reading source

`tryst/asm` is to give what `rust/asm` gives for every input, on
detrytus itself (Tryst stage 5). It follows the Rust one pass by pass,
and differs in what it keeps:

- **A statement is three words**: where its line starts, its mnemonic,
  and where its items start. Names are numbers and an operand is read
  into tokens once, mostly a word each, since layout reads it again in every
  round. A line number is counted, and the text an error quotes is
  rebuilt from the source, only when there is an error. MEASURED on our
  largest compiled program, 174,635 lines: the heap grows by 69
  trytes a line, 29 of them the text.
- **A place is one number over all the files**, each file from a base of
  its own, so a statement needs no file.
- **References to local labels are looked for in the text**, not among
  the tokens, because the Rust one replaces 1b and 1f in an operand
  before it reads a token: in `0t+0b` the 0b is one, and one after a
  character that is no token must lead somewhere too.
- **A walk over text goes by characters.** The second tryte of a
  character can be a blank's or a newline's number: U+2692 is -1, 32.

`rust/cli/tests/tryst_asm.rs` runs it on the bare machine and compares.
Files go in and the result comes out on a disk, as they would for a
program on that machine; its files hold their real paths, since there
are no links to follow.

### 2026-12-31 · The assembler in Tryst: values, layout, instructions

The two passes of `rust/asm`.

- **What is wrong with a value is a kind, not text.** Layout asks for
  values that are not known yet, for `li` and for the checks it looks
  back at, and text for each would fill the heap. The message is made
  once, from the operand's text.
- **An operand is judged by its text where the Rust one does so.** `r-1`
  is a register and `r - 1` is none, though the tokens are the same, and
  `imm(reg)` splits at the last `(`. The common shape, `( name )` at the
  end, is taken from the tokens: a value of three words before it must
  not be mistaken for them.
- **Only some of `decode`'s rules are here**, those a word made from
  fields that fit can break: the order of `lwm`'s registers, the
  registers of the block operations, and what lies above a table or a
  CSR number. A new rule in `decode` needs a look at `isa.tst`.
- **Layout keeps one word for a statement**, its address, and 1 more for
  an instruction of two words. Its size is found again in the second pass.
- **The image is runs of trytes in the order written**, each by one
  section, sorted by address, in place of a map. That finds an address
  written twice and who wrote it first, and its memory is reserved once,
  from what layout counted.

MEASURED on the largest compiled program, 174,633 lines: the heap grows
by 75 trytes a line and it takes 8,900 steps a line, reading included.

### 2026-12-31 · The assembler in Tryst: `.gp` and `.float`

- **A statement under `.gp` is not written anew.** The Rust one makes
  `addi rd, gp, (x) - (E)` of an `la` before layout, as text. Here both
  passes follow which `.gp` is in force and the second works out the
  difference, so nothing is kept for a statement. The text is made only
  for an error, and x and E count as one or two parentheses deeper than
  they are written, as they are there.
- **A float takes 12 digits, and then a boundary.** Those 12 give the
  significand but for which side of a half way the literal is on. The
  digits after them are held against that half way's own, one at a time,
  so a literal may have any number and each costs the same. The half way
  at the bottom of an exponent's range is not in the middle of a place:
  the float after the largest significand is two places on.
- **`tryst/asm/decimal.tst` is not in the library.** `float_text.tst`
  there has big numbers of the same kind, for writing floats, but they
  are its own; nothing else reads decimals yet.

MEASURED: `.float 3.141592653589793` takes 17,000 steps, and one of 17
digits near the smallest floats 59,000.

### 2027-01-01 · The assembler in Tryst: compressed instructions

- **Nothing is kept about a pair but its address.** Only statements next
  to each other share a word, so the second one's address, 1 less than
  the word's, says it all. Which may go in a slot is one more tryte for
  each statement.
- **A round lays everything out again, but does not read the source
  again.** The rounds are those of the Rust one, each without all that did not fit,
  since where things go depends on them.
- **Whether a word fits a slot is asked of the word**, encoded in full
  as for a place of its own. So there is one way to encode, and a slot
  is refused where the full instruction would be too.
- **What a `c.` mnemonic stands for is a table in `isa.tst`**, a letter
  for each operand of the full instruction. `c.lwsp` and those like it
  put their operand in text of their own, `(x)(sp)`, as in the Rust one:
  that is what an error quotes.

MEASURED on the largest compiled program with its `.compress` lines,
174,635 lines: 76 trytes of heap and 19,000 steps a line, where without
them it takes 75 and 9,000.

### 2027-01-01 · Before the compiler in Tryst: limits the two can share

The compiler in Tryst must give what the Rust one gives, for every
program. Where the Rust leaned on numbers or tables that Tryst has not,
the Rust changed, since only absurd programs see it:

- **A type's size is at most the largest `Word`,** half of memory, where
  it was all of it: a size is a `Word` in Tryst. The zero statics
  together end below the largest address for the same reason; two of them
  could pass it before, and the program began at no address.
- **A frame is at most 59,049 pages,** the RAM `detrytus` gives by
  default. The back end writes up to three lines for each page of a
  frame, so a local of 2 x 10^12 words kept it busy for minutes. It is
  the back end's limit, so Trice and `ll` have it too.
- **A number's errors no longer depend on 2^127.** A malformed one is
  `bad number` and a tuple field too large is past the tuple, however
  many digits they have.
- **A character in an error is shown as it is, with its number if it is
  past ASCII.** Rust's own form asks Unicode tables which ones to escape.
  Rejected: the character alone, since a no-break space pasted from a web
  page then looks like nothing.

**`TRYST_CASES` is in the compiler and not in its tests' helpers.** The
tests write their sources in some ten ways, with crates and options given
after the files are written. The loader sees all of it, and a new test is
a case without being listed.

### 2027-01-01 · The compiler's back end in Tryst

`tryst/compiler/back/` gives what `rust/tc/src/alloc.rs` gives, line for
line. It came before the front end, out of the order the passes run in:
it is most of the time a compile takes, so if it were too slow, this was
the place to learn that.

- **What is compared is a function as the lowering hands it over,** not a
  program from its source, since there is no front end yet.
  `alloc::watch` is the one hook for it: nothing is kept unless a caller
  asks.
- **A line is numbers, not text:** an operation and four words, 15
  trytes. The Rust one parses and writes text between its passes. So
  registers are ordered here as their names would be as text, where the
  Rust's order comes from that: `%far10` is before `%far2`
  (`spill.tst`, `key`).
- **Merging copies keeps counts** of each register's neighbours and of
  its busy ones, as the Rust does. The first version here counted them
  again for each copy, and 1,000 lines of `s = s + r(s)` took 280 M
  steps, where they take 37 M now.
  What was merged away leaves a list when a walk meets it, or a long list
  is walked over and over for the few left in it.
- **It uses the assembler's `names` and `text` as they are,** from the
  crate `asm`. A smaller crate root over the same files would save what
  loading the assembler takes; nothing needs that yet.
- **An oddity is kept:** a block operation that writes two registers
  saves `ra` as a call does. It costs a store and a load and is not wrong.
  The two change together or not at all.

MEASURED, on the functions of 1,758 programs of the compiler's tests, and
of every Tryst program of trylobite, 90 with its tests: 16,400 to 16,700
steps for a line of assembly over each set as a whole. Single programs
differ: the assembler takes 17,500, this back end 21,900. The most heap for a whole program's
functions is 3.7 M trytes beside the text, for one of 48,000 lines, and
3.0 M for the file system's tests, 145,000 lines.

**Those figures are of programs people wrote, not a bound.** Two shapes
cost far more a line, the longer one function is (MEASURED on `fn main`
with V variables and the statements `v[i % V] = v[i % V] * v[(7 * i + 1)
% V]` for i below N; which are multiplied matters much):

| V | N | lines of assembly | steps a line | heap, M trytes |
|---|---|---|---|---|
| 20 | 500 | 795 | 229,000 | 1.2 |
| 20 | 2,000 | 2,295 | 672,000 | 5.6 |
| 100 | 1,000 | 4,047 | 202,000 | 11.0 |
| 200 | 2,000 | 8,447 | 284,000 | 36.4 |

With few variables the steps grow with nearly the square of N, by the
merging: each merge marks all that is beside
the larger class (`mark_near`), where the Rust looks a pair up in a set.
A set of pairs here would mend that. With many the heap grows with V times N, by the graph: each
value made has all that is live beside it, and the Rust's graph grows the same
way. Generated code may look like this; if it comes to matter, start
there.

**What the comparison cannot see unless it is made to** (each was missed
once): a refused program, whose functions were thrown away with the
refusal; an instruction no test wrote with its result unread (`tins`);
offsets far enough to wrap a word. So refusals are compared too, and
random functions (`rust/cli/tests/random`) go beside the programs.

**The comparison runs many programs at a time.** Each start of the
machine costs the JIT some 0.2 s of work, more than most programs take.

### 2027-01-01 · The compiler in Tryst: from source to tokens

`tryst/compiler/front/` begins the compiler's front end, with what
`rust/tryst/src/lex.rs` does.

- **A word in a token is a number,** from the table the assembler uses
  for its names. What the compiler knows by name (keywords, signs, `Copy`)
  goes in first, so its numbers are constants and a `match` can be on
  them (`known.tst`).
- **What is compared is the text Rust's `{:?}` gives,** which the test
  program writes too (`bare/tokens.tst`). So the Rust side needs nothing
  of its own, and what is added to a token there cannot be forgotten.
- **Broken programs are compared too:** a good one with a piece taken
  out, doubled, or exchanged for another.

MEASURED on this repository's 8,924 lines of Tryst: 4,400 steps a line,
and 142 trytes of heap if a whole program's tokens are kept. The parser
need keep only one file's.

### 2027-01-01 · The compiler in Tryst: from tokens to a tree

`tryst/compiler/front/` makes of tokens the tree `rust/tryst/src/parse.rs`
makes, with the same ids, lines and refusals.

- **A node is 15 trytes: what it is, three words, and its line.** Its
  number is the Rust's `ExprId`, so what a later pass learns of it goes in
  a `Vec`. What does not fit in three words is a list elsewhere
  (`rows.tst`): arguments, arms, links.
- **Nodes are in one `Vec`, not each in a `Box`.** REASONED from counted
  nodes, not built: a boxed node holds its number too, so it takes 18
  trytes at least, 4.2 M for the 231,131 nodes of trylobite's Tryst, where
  they take 3.5 M in the `Vec`, which may have as much again to spare while
  it grows. So the sizes do not settle it. Two other things do: a tree of
  boxes 1,000 deep is dropped by recursion, and a later pass could not
  find a node by its number.
- **One loop reads all binary operators, by how tightly each holds,**
  where the Rust has a function for each level. Nesting then costs less
  stack. MEASURED on some fifteen shapes nested as deep as is allowed: the
  most is 104,000 trytes of a stack of 4.8 M, for struct literals in each
  other with an operator of every level before each; closures alone take
  57,000. A chain, as `a + b + c`, takes none.
- **The tree is compared as Rust's `{:?}` text, as the tokens are**
  (`bare/tree.tst`). What that text lacks is not compared: of a `for`'s
  variable, which is a node of its own here, the program itself checks the
  rest.

MEASURED on the 71,918 lines of trylobite: 135 trytes of heap a line,
and 9,700 steps; on this repository's 11,893, 132 and 10,700. That
is the whole tree and the tokens of the largest file.

**What the comparison missed until mutants of the Tryst showed it:** the
second file of a program, where the numbers go on; a struct literal in
brackets inside a condition; many things side by side, where only nesting
was tried; and a part that did not count for its expression's height.

### 2027-01-01 · The compiler in Tryst: a program's files

`tryst/compiler/front/load.tst` reads what `rust/tryst/src/load.rs` reads,
in its order: the root and each crate's, then what their `mod`s name as
those are met, level by level, and the library last. That order decides
which of two errors is the one reported.

- **The list of modules is also the list of what is still to be read.** A
  module's place in it is its number, and is what tells it from another.
  Its file's name does not: a program may have a `library/vec.tst` too.
- **The library comes from a directory the caller names,** through the
  same trait as all files, where the Rust has it in itself. Its errors
  still name `library/vec.tst` alone, as the Rust's do.
- **With a crate given, the library is read twice,** as in the Rust: a
  crate may not have a name of the library's, which is said before any
  file is read, and the library's nodes are numbered last. That costs
  some 16 M steps, a ninth of a second.
- **The built-in names and the registers are numbers in `known.tst`** from
  here on, since a crate may not have one. No name may be a register's,
  which the next pass asks of every one.

MEASURED, the library included: the assembler is 5,573 lines, which take
13,900 steps and some 170 trytes of heap each, and the front end's test program
12,800 and as much on 9,315 lines.

**The quick tests have a library of a few lines.** An unoptimised build
runs some 3 M steps a second, so the real one takes seven seconds to
read, for every program. With it the new tests took 340 s. The real one is
read in the optimised run.

### 2027-01-01 · The compiler in Tryst: what names stand for

`tryst/compiler/front/resolve.tst` and the files it names find what
`rust/tryst/src/resolve.rs` finds, and refuse what it refuses, in its
order.

- **What a node stands for is in one list by node** (`Defs.nodes`), the
  uses and the bindings both, where the Rust has a map for each: no node
  is both. What few nodes have (a closure's locals, a guard's copies, the
  type before a projection) is in ordered maps.
- **An item's number is its place in the tree,** `mod`s and `use`s
  counted, where the Rust numbers what is left without them. The
  comparison translates. A type parameter's number is its place among all
  the program's, not its item and its place there.
- **A name is looked up by a number that holds the module and whether it
  is a type or a value,** in the same kind of table as the paths'.
- **The walk of the bodies recurses, as the Rust's does.** MEASURED: a
  chain of 1,000, as deep as a tree may be, takes 565,000 trytes of a
  stack of 4.8 M, 565 a level, where the parser takes none for it. What
  nests otherwise takes 79,000 at most. So a later pass that recurses has
  some 4,800 trytes for a level.

MEASURED, the library included: 1,900 steps and some 80 trytes of heap a
line for the assembler, 1,970 and as much for the front end's own test
program. That is a seventh of what reading the files takes. With it the
front end holds some 250 trytes a line, of the 900 allowed.

**The cases the Rust's tests keep have one library in common, and that was
nearly all of the work:** 16 M steps to read it for a program of three
lines. In `every_program` those of one file have a library that declares
every name of the real one with nothing in it, which takes the 3,752
programs from more than eight minutes to 72 s. It has to keep the
signature of an `extern fn`, which a program may declare too, and which of
a trait's functions have a body. Without that it refused 44 good programs,
and as both compilers did, nothing showed it: so the test now asks the
Rust about each with the real library too.

**Mutants made by rule, not by choice, showed what the list lacked:** each
comparison turned, each condition made true and false, each `?` and many
statements taken out, 929 in all, of which 65 lived. Much of it was an
error in something nested that nothing else repeats: in the first of two
alternatives, a `struct`'s own parameters, the body of a `while let`. With
programs for those 21 live, which by reading change nothing a program
shows.

**What neither the list nor the random programs had: `Self` as a name that
is declared.** It is an ordinary name, so a type parameter, a `struct` or a
`use` may have it. Two differences were there, which a reader of both
compilers found.

### 2027-01-02 · The compiler in Tryst: types and constants

`tryst/compiler/check/` has the first half of what the Rust checker does of
items (`Checker::program`), in its order: what a struct or an enum holds,
its size and what it derives, the type each `impl` is for and its
associated types, and the constants. The other half is the next entry.

- **A type is a number.** Each distinct one is held once, so equal types
  have equal numbers, and what is asked often (its parts, whether a
  parameter is in it) is kept by that number. The Rust compares trees.
- **The comparison is one-sided until the checker is whole.** What the
  Rust takes, the Tryst must take, with every item's line equal and no
  node's type other than the Rust's, nor one missing in a listed program
  that has no functions. What the Tryst refuses, the Rust must
  refuse with the same words at the same line. What only the Rust refuses
  is a later half's, and the test prints each such message with its count,
  to be read. `types.txt` has the programs that both must refuse.
- **Constants come before all else, in both compilers.** So none is asked
  for from deep in the expression that names it, and a chain of them takes
  a list, not the stack.
- **A pass that recurses may take some 4,800 trytes of stack a level; the
  most any of these takes is 1,150.** MEASURED, at most: 285,000 for a
  chain of 250 structs that derive, and at 1,000 levels 845,000 for a sum,
  770,000 for casts and 325,000 for tuples in tuples.

MEASURED, the library included: 740 steps and 18 trytes of heap a line for
the assembler, 5,589 lines, where resolving its names takes 1,900 steps.
Of the 4,846 programs the Rust's tests keep, 2,433 have an item this half
looks at: 1,685 come out alike, 99 are refused alike, and the other 649
the Rust refuses in a later check. None is refused for another reason.

**The port found three kinds of fault in the Rust,** each fixed there
first: associated types defined by themselves, bounds not checked where a
`struct`'s type is written, and constants that name themselves in a length
or something that is no constant.

**Mutants by rule, as for the names,** showed mostly missing programs: two
`impl`s whose types differ only within, an error in a module that is not
the last, a type that meets itself 64 times and one more. Two pieces of
code nothing needed went. What still lives is an equality of two limits no
program can hit, a search that only repeats work, or code the other half
or bodies will use (type variables, `Never`, an error that has to say `the
prelude's`).

### 2027-01-02 · The compiler in Tryst: bounds and signatures

The other half of what the checker does of items: whether a type meets the
bounds of the `struct` or `enum` it is given to, `Fn` bounds, `impl Drop`,
what each function takes and gives, and whether an `impl`'s methods are as
their trait declares them.

- **Statics and `const fn` go with the bodies.** The Rust checks a static's
  type and value, a `const fn`'s body and every other body in one last walk
  over the items. Ported apart, the first of two errors would be another.
- **A bound is checked where the type is written, and some only later.** An
  `impl` may not be known yet when a type is read, so such a use is put by
  (`to_bound`) until all are, in the order written.
- **Order matters.** The types in `where` clauses, those in `Fn` bounds,
  the uses put by, `impl Drop`, the `where` bounds on types without
  parameters, signatures, and those of `impl`s against their traits': a
  program with an error in two of these must name the first. `types.txt`
  has one for each pair, and each two neighbours swapped are noticed.
- **The bounds in scope are the item's and the one method's.** Most of the
  rules first broken unnoticed were here: no program had a method lean on
  another's bound.

MEASURED: both halves take 1,210 steps a line for the assembler, 5,589
lines with the library, where the first took 740, and at the highest 9
trytes of heap a line more. Of the programs the Rust's tests keep, 2,856
have an item to check: 1,786 come out alike, 514 are refused alike, and the
other 556 the Rust refuses in a body, a static or a `const fn`. The deepest
type with a bound takes 50,138 trytes of stack.
