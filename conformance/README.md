# The conformance suite

Machine and assembler behaviour, stored as data: each case is an
assembly program and what assembling and running it must produce. Any
implementation of detrytus could run the same cases: they were first
run on the Python tools, then held the Rust ones to the same results
before the Python ones were removed (see
[`docs/rust-plan.md`](../docs/rust-plan.md)).

```bash
cargo test -p detrytus-conformance
```

The runner, [`rust/conformance/tests/conformance.rs`](../rust/conformance/tests/conformance.rs),
checks each file's format, assembles each case and runs it on the core,
twice: on rounds mode's RAM layout and on parallel mode's (`PackedRam`,
docs/platform.md), which must pass alike and end alike.

## Layout

| Directory | Covers |
|-----------|--------|
| `cpu/` | integer and tritwise instructions, branches, memory, atomics |
| `traps/` | traps, delegation, interrupts, the timer, single step |
| `paging/` | translation, permission faults, superpages, the TLB |
| `bundles/` | compressed bundles: both slots, linking, branches, traps in a slot, `sys` and `tval` |
| `harts/` | several harts: starting and stopping, mailboxes, group sends, `wfi`, the shared clock, hot-plug |
| `devices/` | the interrupt controller, console input states and the block device |
| `asm/` | the assembler: layout, local labels, sections, and its errors |
| `link/` | objects and the linker: relocations, placing sections, and the errors of both |
| `examples/` | the programs in `examples/`, run as shipped |

`paging/` also holds shared assembly: `tables.s` (constants and base
page tables), `boot.s` (firmware that enables paging and drops to a
ring), and `user.s` and `kernel.s`, which put them together for a
program that runs in ring −1 or ring 0. Page tables are built
statically with `.org` and `.word`, so a case's whole machine state is
in its source.

## Format

A file holds one or more cases, and optionally defaults for them:

```toml
[defaults]
postlude = '''
        li    t6, -39366
        sw    a0, 0(t6)
'''

[[case]]
name = "add"
program = "li a1, 7\nli a2, -3\nadd a0, a1, a2"
expect.exit_code = 4
expect.registers = { a1 = 7, a2 = -3 }
```

### Case keys

| Key | Meaning |
|-----|---------|
| `name` | required; unique in the file, no `/` |
| `program` | assembly source, inline |
| `source` | a file to assemble, relative to the case file |
| `sources` | several files (sources or `.dti` images) loaded together |
| `objects` | several inline sources, each assembled as an object ([`docs/linker.md`](../docs/linker.md)), linked in order |
| `prelude`, `postlude` | text put before and after `program` |
| `ram_pages` | RAM size in pages; default 729 |
| `max_steps` | step limit; default 100000 |
| `input` | text queued on the console's input |
| `console_open` | `true` leaves the console open once `input` is read, as the debugger does: reads give `CONSOLE_EMPTY` (−1) rather than `CONSOLE_CLOSED` (−2); default false, as `run` |
| `disk_blocks` | attach a block device with this many blocks, all zeros, held in memory; default 0, no disk |
| `net_loopback` | `true` attaches the network device to a loopback link, which hands every frame sent straight back; default false, no link |
| `device_latency` | `realistic` (the default) or `none`: `none` drops the block device's and the network device's stated rounds, so a command finishes in the next round (the link's 1,000-round look is not one of them) |
| `strict_fence_i` | `true` keeps each hart's decoded code until its own `fence.i`, as `run --strict-fence-i`; default false |
| `harts` | harts present at reset, numbered outward from 0; default 1 |
| `hotplug` | a list of `{ time = T, add = H }` or `{ time = T, remove = H }` |

Exactly one of `program`, `source`, `sources` and `objects`. Any key but `name`
may also be given in `[defaults]`, and a case's own value wins. An
inline program is assembled as if it were a file in the case file's
directory, so `.include` paths start there, and errors name the case:
`cpu/integer.toml [add]:3`. Lines count from the start of the
assembled text, prelude included. Objects are named by their place in
the list as well, `link/link.toml [calls] #2`, and the linker calls
them `#1`, `#2` and so on.

The machine is the platform of [`docs/platform.md`](../docs/platform.md),
with its entropy source seeded with 1. The image is loaded and hart 0
starts at address 0 in ring +1.

### Expectations

Under `expect`. Exactly one outcome:

| Key | The run must |
|-----|--------------|
| `exit_code` | power off with this code |
| `step_limit = true` | still be running after `max_steps` steps |
| `unhandled_cause` | stop on a trap with this cause, its bank's `tvec` being 0, on hart `unhandled_hart` (default 0) |
| `asm_error` | fail to assemble, with exactly this message |
| `link_error` | fail to link, with exactly this message (the linker's messages carry no source line) |

`asm_error` is the message alone, without the file, line and source line
an assembler prints around it; `asm_error_line` may give the line it
must be reported at. A case that expects an assembly error takes no
other keys under `expect`.


and, for a run, any of these checks on the state it stops in:

| Key | Checks |
|-----|--------|
| `console` | the console's whole output, exactly |
| `ring` | hart 0's current ring |
| `registers` | `{ name = value }`, hart 0's, by any register name (`a0`, `r1`, `sp`) |
| `csrs` | `{ name = value }`, hart 0's, read with ring +1's privilege |
| `words` | `{ "address" = value }`, the word centred on a physical address |
| `trytes` | `{ "address" = value }`, a tryte at a physical address |

Values are integers in balanced range. TOML keys must be strings, so
addresses are quoted.

Unknown keys are errors, so a misspelt expectation cannot pass silently.

## Adding a case

Behaviour a program can observe, and how the assembler lays a program
out or rejects it, belongs here, not in a Rust test. Then make sure the
case can fail: break the code it guards, watch the case go red, and
restore it (AGENTS.md, Tests). What only the command's interface shows
(listing text, the debugger, include files on disk, messages) is held to
the transcripts in `rust/cli/tests/golden/`.
