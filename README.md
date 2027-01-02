# detrytus

A computer that counts in threes. detrytus is a balanced-ternary CPU
design, with the tools to program it: an assembler, an emulator that
runs programs at tens of millions of instructions a second, a debugger,
and compilers for a small C-like language and for Rust.

There is no hardware. The machine exists as a specification and as
software that behaves exactly as the specification says, so you can
write programs for it, run them, and see what computing on three-valued
digits is like. There is even an operating system for it,
[trylobite](https://github.com/sgaduuw/trylobite), with a shell, a
filesystem and ssh.

The name is detritus with a tryte in it.

## Wait, ternary?

Almost every computer you have used is binary: each digit (bit) is 0 or
1. A ternary computer uses digits with three values instead, called
**trits**. detrytus uses *balanced* ternary, where the three values are
**−1, 0 and +1**.

Each place in a number is worth three times the one to its right (1, 3,
9, 27, ...), and each digit says whether to subtract that amount, skip
it, or add it. Writing − for −1:

| Number | Balanced ternary | Worked out |
|-------:|:----------------:|:-----------|
| 1 | `1` | 1 |
| 2 | `1−` | 3 − 1 |
| 5 | `1−−` | 9 − 3 − 1 |
| 8 | `10−` | 9 − 1 |
| −5 | `−11` | −9 + 3 + 1 |

A few nice things fall out of this:

- **Negative numbers need no sign bit and no two's complement.** To
  negate a number, flip every trit: −5 is 5 with each digit flipped.
  There are no "unsigned" numbers either; every number is just a number.
- **Rounding is just dropping digits.** Cutting trits off the end of a
  balanced-ternary number rounds it to the nearest value, with no
  special cases.
- **Comparing has three answers built in.** Less, equal or greater fits
  in exactly one trit.
- **More fits in fewer digits.** A *tryte* is 9 trits: 19,683
  different values, from −9,841 to +9,841. A machine *word* is 27
  trits, a range of about ±3.8 trillion.

### The Setun

This isn't just a thought experiment. The **Setun** (1958) and
**Setun-70** (1970), built at Moscow State University, were real
balanced-ternary computers; about fifty Setuns were made. detrytus asks
what a ternary machine would look like if it had kept evolving alongside
binary CPUs for another fifty years.

It is **not** a Setun emulator and cannot run Setun programs. It shares
the number system, and the idea that a machine built on it can be
simpler than a binary one. Everything else is a modern design:

| | Setun (1958) and Setun-70 (1970) | detrytus |
|---|---|---|
| Word | 18 trits (Setun), with 9-trit short words | 27 trits; a tryte is 9 trits |
| Design | accumulator machine (Setun); two-stack machine (Setun-70) | RISC load/store with 27 registers, like RISC-V or ARM |
| Hardware | ferrite cores and diodes | a specification and a software emulator |
| For an operating system | none in the modern sense | privilege rings, traps, virtual memory, a timer, interrupts, up to 729 cores |

## What makes it ternary, not binary in disguise

Where ternary lets a feature be simpler than its binary equivalent, the
design takes the simpler form ([`docs/isa.md`](docs/isa.md) section 2
explains each):

- A compare gives a trit (−1, 0 or +1), and `br3` jumps three ways on
  it. A binary search needs one compare per step, not two.
- `not` and `neg` are the same instruction, since flipping trits is
  negating.
- Multiplying or dividing by 3 is a shift.
- One instruction, `tlut`, can compute any of the 19,683 possible
  functions of two trits: ternary AND, OR, XOR and every other one.
- Memory pages, words and tables are centred on their addresses, so
  splitting an address into page and offset is just cutting it into two
  groups of trits.
- The sign of a page number says what it is: positive pages are RAM,
  negative ones are devices, page zero is the boot firmware.
- Floating point is ternary too, with every result rounded once.

## Try it

You need a [Rust toolchain](https://rustup.rs), 1.97 or later. Install
the `detrytus` command:

```bash
cargo install --git https://github.com/sgaduuw/detrytus detrytus-cli
```

To run the examples, get a copy of the repository:

```bash
git clone https://github.com/sgaduuw/detrytus
```

```bash
cd detrytus
```

### Hello

```bash
detrytus run examples/hello.s
```

```
Hello from a balanced-ternary machine!
```

`run` assembles the program, loads it and runs it until it switches the
machine off. [`examples/hello.s`](examples/hello.s) is twenty lines of
assembly that writes one character at a time to the console device.

To see what the assembler made of it, `asm` prints every word as trits
next to the instruction it encodes (`+` is 1, `-` is −1), then the line
of source it came from:

```bash
detrytus asm examples/hello.s
```

```
  0  0000000000000000000+-+0++0+  auipc t0, 0                   la    t0, message
  3  000000000000+0+-+-++-+0++-+  addi t0, t0, 29               la    t0, message
  6  000000-000000000000+0-0++-+  addi t1, zero, -19683         li    t1, CONSOLE_OUT
...
```

Addresses go up by 3 because memory is addressed by tryte and an
instruction is a word of three trytes.

### Type at it

```bash
echo "hello, ternary world" | detrytus run --input - examples/echo.s
```

```
HELLO, TERNARY WORLD
```

`--input` feeds the program's console from a file, or from stdin with
`-`. Without it, at a terminal, `run` gives a **live console**: what you
type reaches the program as you type it. Ctrl-] stops the machine.

### Debug it

[`examples/bsearch.s`](examples/bsearch.s) is a binary search using the
three-way branch. Run it, then stop it where the search starts:

```bash
detrytus run examples/bsearch.s
```

```bash
detrytus debug examples/bsearch.s -b bsearch
```

```
breakpoint 1 at 54 <bsearch>
detrytus debugger. 'help' lists commands; 'help CMD' explains one.
=> 0 <start>  [ring +1]  addi sp, zero, 59049
(dt) continue
stopped: breakpoint 1 at 54 <bsearch>
=> 54 <bsearch>  [ring +1]  addi t0, zero, 0
(dt) print $a2
27  0t00000000000000000000000+000
```

The key being looked up is 27, shown in decimal and in balanced
ternary. The debugger also steps, watches memory, catches traps and
looks at each core ([`docs/debugger.md`](docs/debugger.md)).

### More examples

| Example | Shows | Run with |
|---------|-------|----------|
| [`harts.s`](examples/harts.s) | three cores sending each other messages | `--harts 3` |
| [`paging.s`](examples/paging.s) | virtual memory, and a user program making a system call | |
| [`net.s`](examples/net.s) | sending a network frame and reading it back | `--net loop` |
| [`clock.s`](examples/clock.s) | reading the real-time clock | |
| [`entropy.s`](examples/entropy.s) | random numbers from the host | |
| [`console-size.s`](examples/console-size.s) | the terminal's rows and columns | at a terminal |
| [`sections.s`](examples/sections.s) | code and data in separate sections, a shared include | |

```bash
detrytus run --harts 3 examples/harts.s
```

```
hart +1 says hello
hart -1 says hello
```

Cores (harts) are numbered around zero, like everything else here.

### Boot an operating system

[trylobite](https://github.com/sgaduuw/trylobite) is a microkernel
written for detrytus, with a shell, pipes, a filesystem and networking.
Its README walks through building a disk and booting it. Given a disk
image and no program, detrytus boots from the disk:

```bash
detrytus run --disk disk.img
```

At a terminal it stops at a `boot>` prompt first: press Enter, or wait
five seconds, to boot, or type `help`. `boot -s` asks the image to start
single-user, if it knows how.

To put the machine on a network and forward port 2222 on your computer
to its ssh server:

```bash
detrytus run --live --net user --forward 2222:22 --disk disk.img
```

```bash
ssh -p 2222 root@localhost
```

## Options

`detrytus` with no arguments prints every option. The ones you are most
likely to want:

| Option | Does |
|--------|------|
| `--input FILE` | feed the console from FILE (`-` for stdin) instead of the keyboard |
| `--live` | a live console even from a pipe; needed for network forwards to stay up |
| `--max-steps N` | stop after N steps (scripted runs default to 10 million; live runs have no limit) |
| `--stats` | print the step count and exit status at the end |
| `--trace` | print every instruction as it runs |
| `--harts N` | start N cores, 1 to 729 |
| `--plug TIME:HART`, `--unplug TIME:HART` | add or remove a core while running |
| `--disk FILE` | attach a disk stored in FILE; with no program, boot from it |
| `--disk-blocks N` | size the disk, creating the file if it is missing |
| `--net loop` | a network that sends every frame straight back |
| `--net user` | a small private network that reaches the internet through your computer, no root needed |
| `--net udp:LOCAL,PEER` | connect two machines (or QEMU) over UDP |
| `--forward HOST:GUEST` | forward a port on your computer to the machine |
| `--device-latency none` | drop the disk's and network's wait: a block command or a send finishes in the next round (`realistic`, the default, is each device's stated latency) |
| `--clock SECONDS`, `--seed N` | fix the clock and random numbers, so every run is the same |
| `--console-size 24x80` | tell the program the terminal's size |
| `--no-jit` | interpret every instruction instead of compiling hot code |
| `--strict-fence-i` | a core keeps the code it decoded until its own `fence.i`, to test a kernel's `fence.i` (needs `--no-jit`; not with `--threads`) |
| `--threads` | run each core on a thread of its own, for speed with several cores; runs then differ from one to the next (see [`docs/platform.md`](docs/platform.md), Rounds and parallel mode) |
| `--ram packed` | run on the RAM layout `--threads` uses, one step at a time, to check it gives the same result, with the JIT or without |
| `--mix` | count the instructions executed, by kind |
| `--profile FILE`, `--symbols ROOT=FILE` | write the steps each function ran to FILE when the run ends; `--symbols` names user code (implies `--no-jit`; see [`docs/profile.md`](docs/profile.md)) |

### The network

`--net user` puts the machine behind a gateway at 10.0.0.1 that turns
its traffic into ordinary connections from your computer, the way QEMU's
user networking does. The machine gets 10.0.0.15 by DHCP, a name server
at 10.0.0.3 answers DNS, and 10.0.0.1 also stands for your computer
itself, so a server on your 127.0.0.1 answers there. `--forward` lets
connections in the other way. [`docs/platform.md`](docs/platform.md)
describes the network device and every other device.

### How fast is it?

`run` compiles code that runs often into your computer's own
instructions as it goes (a JIT, built on
[Cranelift](https://cranelift.dev)). Compiled code does exactly what the
interpreter would, step for step, so a run gives the same result with
or without it; `--no-jit` turns it off. A scripted run skips ahead when
every core is idle. A live run keeps real time instead, so a program
that sleeps for a second sleeps for a second.

## Writing programs

- **Assembly.** [`docs/assembler.md`](docs/assembler.md) has the syntax
  and directives; [`docs/isa.md`](docs/isa.md) has every instruction.
  `detrytus asm -c` makes object files and `detrytus link` joins them
  ([`docs/linker.md`](docs/linker.md)).
- **Trice**, a small C-shaped language for the machine, where every
  number is signed and a boolean has a third value, "unknown".
  `detrytus tc prog.tc -o prog.s` compiles it
  ([`docs/trice.md`](docs/trice.md)).
- **Rust.** `detrytus ll` translates the LLVM IR that rustc writes, so
  `no_std` Rust programs run, with binary integers carried on the
  ternary machine ([`docs/rust.md`](docs/rust.md)). trylobite's programs
  are written this way.

There is no C compiler. C assumes binary integers and 8-bit bytes all
the way down, and running Linux or existing C software is not a goal
([`CONTEXT.md`](CONTEXT.md) explains why).

## Status

The instruction set is a draft, version 0.19, in
[`docs/isa.md`](docs/isa.md). It will keep changing until the emulator
and trylobite have settled. Implemented in the emulator:

- every integer, trit-wise, memory, atomic, control, system and floating
  point instruction
- compressed instructions (two to a word), which the assembler forms by
  itself
- three privilege rings, traps, interrupts, a timer and paged virtual
  memory
- up to 729 harts, with mailboxes between them and hot-plugging
- a console, a disk backed by a file, a real-time clock, a random
  source, and an Ethernet device

Debug triggers are specified but not implemented yet. A conformance
suite ([`conformance/`](conformance/README.md)) describes the machine's
behaviour as data, so another implementation can check itself against
it.

## Documentation

| Document | Covers |
|----------|--------|
| [`docs/isa.md`](docs/isa.md) | the instruction set: the source of truth for what the machine does |
| [`docs/assembler.md`](docs/assembler.md) | assembly syntax, directives and pseudo-instructions |
| [`docs/linker.md`](docs/linker.md) | objects, the object format and the linker |
| [`docs/platform.md`](docs/platform.md) | the memory map and devices |
| [`docs/debugger.md`](docs/debugger.md) | the debugger's commands |
| [`docs/abi.md`](docs/abi.md) | how compiled code lays out data and calls functions |
| [`docs/trice.md`](docs/trice.md) | the Trice language |
| [`docs/rust.md`](docs/rust.md) | Rust programs through `detrytus ll` |
| [`CONTEXT.md`](CONTEXT.md) | the decisions behind the design, and why |
| [`docs/rust-plan.md`](docs/rust-plan.md) | how the tools moved from Python to Rust |

## Layout

| Path | Job |
|------|-----|
| `rust/core/` | the machine itself: trits, instructions, cores, memory, devices; no dependencies |
| `rust/jit/` | the JIT |
| `rust/asm/` | the assembler, disassembler and linker |
| `rust/tc/` | the Trice compiler and the LLVM IR translator |
| `rust/cli/` | the `detrytus` command |
| `tryst/asm/` | the assembler again, in Tryst, for use on detrytus itself (being built) |
| `tryst/compiler/` | the Tryst compiler again, in Tryst, for the same (begun: its back end, and a program's files to a tree whose names it resolves, and checks its items, but no bodies yet) |
| `rust/conformance/` | runs the conformance suite |
| `conformance/` | the conformance suite, as data |
| `docs/` | the specification and manuals |
| `examples/` | runnable programs |

## Development

[`AGENTS.md`](AGENTS.md) describes how changes are made. To install from
a checkout:

```bash
cargo install --path rust/cli
```

CI runs these on every pull request:

```bash
cargo test
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo fmt --check
```

## License

MIT, see [`LICENSE`](LICENSE).
