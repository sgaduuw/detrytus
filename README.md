# detrytus

A balanced-ternary computer: an instruction set, an assembler, an
emulator and a debugger. If you came here because of the Soviet
**Setun** (1958) or **Setun-70** (1970), the ternary computers built at
Moscow State University, this is a project in their line. It asks what a
ternary machine would look like if it had kept evolving alongside binary
CPUs for another fifty years.

It is **not** a Setun emulator or replica. It cannot run Setun
programs, and its word size, instruction set and design are its own.
What it shares with the Setun is the number system, balanced ternary,
and the conviction that a machine built on it can be simpler than a
binary one.

The name is detritus with a tryte in it.

## Setun and detrytus

Balanced ternary writes numbers with trits of −1, 0 and +1. The Setun
used it because it removes a lot of special cases: there is no sign
bit, negating a number inverts each trit, truncating rounds to the
nearest value, and a comparison naturally has three outcomes.
detrytus keeps all of that. Everything else is a modern design.

| | Setun (1958) and Setun-70 (1970) | detrytus |
|---|---|---|
| Number system | balanced ternary | balanced ternary |
| Word | 18 trits (Setun), with 9-trit short words | 27 trits; a tryte is 9 trits |
| Architecture | accumulator machine (Setun); two-stack machine (Setun-70) | RISC load/store, 27 registers |
| Hardware | ferrite cores and diodes, about 50 Setuns built | a specification and a software emulator; no hardware |
| Operating system support | none in the modern sense | three privilege rings, traps, paged virtual memory, a timer, interrupts, multiple harts with atomics |

So detrytus is ternary in the way the Setun was, and modern in the way
a RISC-V or ARM core is. Where ternary lets a feature be simpler than
its binary equivalent, the specification takes the simpler form and
says why ([`docs/isa.md`](docs/isa.md) section 2).

## The shape of it

- Trits take the values −1, 0, +1. A tryte is 9 trits, a word is 27.
- 27 registers indexed −13..+13, with `r0` hardwired to zero.
- 27-trit instructions. A word can instead be a bundle of two 11-trit
  compressed instructions, for density.
- A compare yields a trit, and `br3` branches three ways on it: the
  instruction the Setun's design points at.
- One integer type: no sign bit, no unsigned variants, and `not` and
  `neg` are the same instruction.
- One `tlut` instruction expresses any of the 19,683 two-input trit
  functions.
- Pages, words and tables are centred on their addresses, so an address
  splits into page number and offset just by cutting trits.
- The sign of a physical page number picks RAM, boot firmware or
  devices; the sign of a trap cause picks interrupt or exception.
- Position-independent code, with a global pointer (`gp`) for short
  access to a program's data.

## Status

The instruction set is a draft, version 0.12, specified in
[`docs/isa.md`](docs/isa.md). It will change until the emulator and the
operating system written for it have settled.

The `detrytus` command, written in Rust, assembles, runs and debugs
programs for the machine. Implemented:

- every integer, tritwise, memory, atomic, control and system
  instruction
- traps, delegation across three rings, the timer, single step and
  paged virtual memory
- up to 729 harts, with a mailbox between them, `wrs` waits and
  hot-plug
- an interrupt controller, a console and a block device backed by a
  file on the host
- an Ethernet network device, looped back or carried over UDP to
  another machine
- compressed bundles, which the assembler forms by itself under
  `.compress`, and gp-relative addressing under `.gp`

- the ternary floating point unit: one-word floats with 21-trit
  significands, every result rounded once

Debug triggers are specified but not implemented yet.

The machine has an operating system being written for it,
[trylobite](https://github.com/sgaduuw/trylobite): a microkernel with
drivers and the filesystem as server processes, a shell with pipes and
redirection, written in detrytus assembly. It is the quickest way to
see the machine do something real. Running Linux is not a goal: C and the Linux kernel
assume binary integers and 8-bit bytes throughout
([`CONTEXT.md`](CONTEXT.md) explains why).

## Try it

Requires a Rust toolchain, 1.97 or later.

```bash
cargo install --git https://github.com/sgaduuw/detrytus detrytus-cli
```

or, from a checkout:

```bash
cargo install --path rust/cli
```

Then:

```bash
detrytus run examples/hello.s
```

```bash
detrytus asm examples/bsearch.s
```

```bash
detrytus debug examples/bsearch.s
```

`run` assembles a program, loads it at address 0 and runs it until it
writes to the power-off device. It takes several files, sources or
`.dti` images written by `asm -o`, and loads them together. `debug` stops before the first
instruction for stepping, breakpoints, watchpoints and inspection. `--stats` prints
the step count and `--trace` every instruction. `asm` prints a listing with each word's trits
and its disassembly.

`run` compiles hot code to the host's own instructions as it goes (a JIT,
built on Cranelift, for whichever CPU detrytus was built for, using the
features it finds at run time). Compiled code does exactly what the
interpreter would, step for step; `--no-jit` interprets everything.

`--input FILE` gives `run` or `debug` text for the program to read from
the console, `-` meaning stdin:

```bash
echo "hello" | detrytus run --input - examples/echo.s
```

Started at a terminal without `--input`, `run` has a **live console**
instead: what you type reaches the program as you type it, and the run
goes on, with no step limit, until the program powers off. The terminal
is switched to pass every key through (no line editing or echo of its
own, so backspace and Ctrl-C reach the program, which echoes what it
reads), and switched back when the run ends. Ctrl-D closes the
console's input; Ctrl-] stops the machine (exit status 130). While
every hart waits for the clock, it moves at about a million ticks a
second rather than skipping ahead, so a program that sleeps does so in
real time (docs/platform.md, Time). `--live`
asks for this from a pipe too, passing bytes on as they arrive and
closing the console when the pipe ends.

The console knows its size: two registers give the terminal's rows and
columns, following the window as it is resized in a live session, or as
`--console-size 24x80` says ([docs/platform.md](docs/platform.md), The
console's size):

```bash
detrytus run examples/console-size.s
```

The power page has a real-time clock: Unix seconds and microseconds,
from the host, or with `--clock SECONDS` from a fixed start that moves
a microsecond a tick, so a run reads the same time every time
([docs/platform.md](docs/platform.md), The real-time clock). A
monotonic clock beside it, seconds and nanoseconds since the machine
started, never jumps when the host's time is set, for measuring
intervals (The monotonic clock):

```bash
detrytus run examples/clock.s
```

The `entropy` CSR gives random words from the host's own random source,
good enough for keys, or with `--seed N` a repeatable stream
([docs/platform.md](docs/platform.md), The entropy source):

```bash
detrytus run examples/entropy.s
```

`--harts N` starts the machine with N harts (1 to 729), and
`--plug TIME:HART` / `--unplug TIME:HART` add or remove one while it
runs:

```bash
detrytus run --harts 3 examples/harts.s
```

`--disk FILE` attaches a block device whose blocks live in FILE, two
bytes per tryte; `--disk-blocks N` sets its size and creates the file if
it is missing. What a program writes stays in the file for the next run.
With a disk and no program, `run` boots from the disk: a small boot ROM
loads the image block 0's boot record names and starts it
([docs/platform.md](docs/platform.md), Booting from a disk):

```bash
detrytus run --disk disk.img
```

`--net loop` attaches a network device whose frames come straight back,
and `--net udp:LOCAL,PEER` carries each Ethernet frame as one UDP
datagram between a local port and a peer: another detrytus, a QEMU
`-netdev dgram` backend, or a bridge to the host's network. `--net user`
puts the machine on a small network of its own behind a gateway at
10.0.0.1 that translates its traffic to the host's sockets, as QEMU's
user networking does: pings, UDP and TCP connections go out to
wherever the host can reach, with no root and no TAP device, and
10.0.0.1 itself stands for the host, so a server on the host's
127.0.0.1 answers there. A name server at 10.0.0.3 answers DNS
queries for addresses from the host's own resolver, and the gateway
hands out an address by DHCP (10.0.0.15). `--forward 2323:23` lets the
host in: a connection to the host's port 2323 reaches the machine's
port 23. Use it with `--live`, since the far end keeps
real time. `--mac` sets the interface's address.

```bash
detrytus run --net loop examples/net.s
detrytus run --net udp:5555,5556 kernel.dti   # and the other end: udp:5556,5555
detrytus run --live --net user kernel.dti
detrytus run --live --net user --forward 2323:23 --disk disk.img   # telnet localhost 2323
```

`--mix` counts instructions by mnemonic and how many of each a
compressed form (docs/isa.md 6.1) could stand for: `run --mix` counts
what executed, `asm --mix` what a source file holds, with how many words
pairing compressible neighbours into bundles would save. It is how the
compressed table is judged against real code.

`detrytus tc FILE.tc -o FILE.dti` compiles a program in Trice, the
machine's first compiled language ([`docs/trice.md`](docs/trice.md)).
`detrytus ll` translates the LLVM IR rustc writes, so `no_std` Rust
programs run too, with binary integers carried on the ternary machine
([`docs/rust.md`](docs/rust.md)).

`detrytus asm -c FILE.s -o FILE.dto` assembles a file into an object,
and `detrytus link` puts objects together into an image, so a program
can be built from separately assembled files that share their global
names ([`docs/linker.md`](docs/linker.md)).

Running `detrytus` with no arguments lists every option.

## Documentation

- [`docs/isa.md`](docs/isa.md): the instruction set, the source of
  truth for what the machine does.
- [`docs/assembler.md`](docs/assembler.md): source syntax, directives
  (`.compress`, `.gp`, `.assert` and the rest) and pseudo-instructions.
- [`docs/linker.md`](docs/linker.md): objects, the object format and
  the linker.
- [`docs/platform.md`](docs/platform.md): the emulated memory map and
  devices.
- [`docs/debugger.md`](docs/debugger.md): the debugger's commands.
- [`docs/abi.md`](docs/abi.md): how compiled code lays out data and
  calls functions.
- [`docs/trice.md`](docs/trice.md): Trice, the C-shaped language that
  `detrytus tc` compiles.
- [`docs/rust.md`](docs/rust.md): Rust programs, through rustc's LLVM IR
  and `detrytus ll`.
- [`CONTEXT.md`](CONTEXT.md): the decisions behind the design and why
  they were made.
- [`docs/rust-plan.md`](docs/rust-plan.md): how the implementation
  moved from Python to Rust. The first implementation was Python; the
  Rust tools reproduced its output exactly before it was removed.
- [`examples/`](examples/): runnable programs.
- [`conformance/`](conformance/README.md): the conformance suite,
  machine behaviour as data that any implementation runs.
- [trylobite](https://github.com/sgaduuw/trylobite): the operating
  system written for the machine.

## Layout

| Path | Job |
|------|-----|
| `rust/core/` | the machine: trits, the instruction set, the hart, privilege, paging, the bus and devices, images; no dependencies |
| `rust/jit/` | the JIT: hot code compiled to host code with Cranelift |
| `rust/asm/` | the assembler, disassembler and linker |
| `rust/cli/` | the `detrytus` command: `asm`, `link`, `run`, `debug`, `tc` and `ll` |
| `rust/conformance/` | runs the conformance suite on the assembler and core |
| `conformance/` | the conformance suite, as data |
| `docs/` | the specification and the tools' manuals |
| `examples/` | runnable programs |

## Development

[`AGENTS.md`](AGENTS.md) describes how changes are made. These checks
all run in CI:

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
