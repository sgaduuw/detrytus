# AGENTS.md

Instructions for AI coding agents working on detrytus. Read this before
your first change. Its companion, [`CONTEXT.md`](CONTEXT.md), records the
decisions behind the design and why they were made; read the relevant
entries before changing anything they cover, and add an entry when you
make a decision of the same weight.

## What detrytus is

A balanced-ternary CPU architecture in the line of the Soviet Setun
(1958) and Setun-70 (1970), reshaped around what a modern operating
system expects from a core. The repository holds:

- **The ISA specification**, [`docs/isa.md`](docs/isa.md). It is the
  source of truth for what the machine does.
- **The `detrytus` tools in Rust**: a core (`rust/core/`), an assembler
  and linker (`rust/asm/`), the Trice compiler (`rust/tc/`, [`docs/trice.md`](docs/trice.md)),
  which also translates rustc's LLVM IR ([`docs/rust.md`](docs/rust.md)), the Tryst
  compiler (`rust/tryst/`, [`docs/tryst.md`](docs/tryst.md)), a native ternary-first
  language, and a command line with `asm`, `link`, `run`, `debug`, `tc`, `tryst` and
  `ll` (`rust/cli/`).
- **The conformance suite** ([`conformance/`](conformance/README.md)),
  machine and assembler behaviour as data, and **examples**.

The tools were first written in Python; the Rust ones replaced them,
output for output, and the Python ones were removed
([`docs/rust-plan.md`](docs/rust-plan.md)).

The target is an operating system of its own, a microkernel in a
separate project,
[trylobite](https://github.com/sgaduuw/trylobite). Running Linux or other C-era binary
software is not a goal (CONTEXT.md explains why).

## Tooling

A Rust toolchain, 1.97 or later (Cranelift's minimum, for the JIT; the
core alone builds with 1.88).

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run -p detrytus-cli -- run examples/hello.s
```

CI runs the three checks on every pull request. Run them yourself before
pushing, each as its own command, and judge each by its exit status. A
pipe (`cargo test | tail`) replaces the tool's status with the pipe's
and hides a failure.

## Where code goes

| Path | Job |
|------|-----|
| `docs/isa.md` | the specification |
| `docs/assembler.md` | assembler syntax |
| `docs/linker.md` | objects, the object format and the linker |
| `docs/platform.md` | the emulated memory map and devices |
| `docs/debugger.md` | the debugger's commands |
| `docs/profile.md` | `run --profile`: steps per function, and how user code is named |
| `docs/abi.md` | the ABI: data layout and the calling convention for compiled code |
| `docs/trice.md` | the Trice language |
| `docs/tryst.md` | the Tryst language: stage 1, what its compiler builds and checks |
| `docs/rust.md` | Rust programs: rustc's LLVM IR translated by `detrytus ll` |
| `docs/wasm.md` | the WebAssembly module: building it, its exports, how a page drives it |
| `docs/rust-plan.md` | how the Rust tools replaced the Python ones (history) |
| `rust/core/src/trits.rs` | balanced-ternary arithmetic on `i64` |
| `rust/core/src/isa.rs` | the instruction set as data: opcodes, formats, fields, CSRs, decode and encode |
| `rust/core/src/compressed.rs` | compressed bundles: slots, what a slot expands to, and which slot a full instruction fits |
| `rust/core/src/alu.rs` | integer and tritwise operations as pure functions |
| `rust/core/src/hart.rs` | one hart: the fetch loop and what each instruction does, and the events a debugger reads |
| `rust/core/src/hart/block_ops.rs` | the block operations (`tmove`, `tfill`, `bsum`, `wsum`): a step's work, progress in the registers, and the fast path on RAM pages |
| `rust/core/src/privileged.rs` | traps, interrupts, CSRs, `tret`, `wfi` |
| `rust/core/src/mmu.rs` | paged virtual memory: the walk, permission checks, the TLB |
| `rust/core/src/memory.rs` | the `Memory` trait, how a hart reaches physical memory and the devices (rounds mode's is the bus), and the `Context` each hart's accesses carry |
| `rust/core/src/bus.rs` | physical memory and the built-in devices, wired to their registers: rounds mode's `Memory`, generic over its RAM layout |
| `rust/core/src/ram.rs` | the `Ram` trait, how the bus reaches the boot page and RAM (harts' accesses, device DMA, loaders), `RamId` (which RAM a kept page pointer is into; never reused), and `TryteRam`, rounds mode's layout: one `i16` per tryte, the reservation table, the decoded-code map |
| `rust/core/src/packed.rs` | `PackedRam`, parallel mode's layout: a word to a host atomic, three tryte lanes and a reservation epoch; in rounds mode a diagnostic (`run --ram packed`), which the JIT runs on too (`packed::jit`: the offsets compiled code uses) |
| `rust/core/src/irq.rs` | the interrupt controller: enables, routes, sources in service |
| `rust/core/src/block.rs` | the block device: its registers and the command in flight |
| `rust/core/src/latency.rs` | `DeviceLatency`: what a block command or a send costs, `realistic` or `none`, one setting both modes read; and `TimeBase`, what the bus's clock counts, which picks the figures `realistic` means: rounds mode's in rounds, parallel mode's in host microseconds (detrytus-parallel sets it) |
| `rust/core/src/net.rs` | the network device: its registers, the frame in flight, frames waiting for a buffer, and the `Link` trait with the loopback link |
| `rust/core/src/clock.rs` | the real-time clock: Unix time from the host, from a fixed start a microsecond a tick, or as the host last told it (WebAssembly) |
| `rust/core/src/harts.rs` | the hart controller: hart states, mailboxes, group sends, hot-plug events |
| `rust/core/src/image.rs` | the `.dti` image format: reading and writing |
| `rust/core/src/entropy.rs` | the seeded entropy source |
| `rust/core/src/machine.rs` | the platform wired together, and the harts run in rounds |
| `rust/core/tests/` | the spec sync test, `memory_runs.rs`: the bus refuses a block run that is empty or leaves its page, and `ram_layouts.rs`: seeded runs of accesses agree on `TryteRam` and `PackedRam`, and on both a code write leaves other pages' marks current, and `jit_pointers.rs` and `packed_jit_pointers.rs`: the pointers the JIT keeps into each layout, modelled for Miri, and `fetch_after_code_write.rs`: a hart's fetch ordered after another hart's code write, modelled for Miri |
| `rust/asm/src/` | the assembler: `expr`, `source`, `gp` (`.gp`), `operands`, `pseudo`, `slots` (`c.` mnemonics), `assembler`, `disasm`; `error` and `pyrepr` keep messages as the Python assembler had them, `text` splits lines and words, by ASCII characters only; `object` (the object format) and `link` (the linker) |
| `rust/tc/src/` | the Trice compiler: `lex`, `parse` (into `ast`), `codegen` (types are checked as code is made, on virtual registers), `alloc` (the back end: registers, redundancy, inlining, frames, tail calls, code that only panics placed after the return; `alloc/fold` folds constants into what uses them, `alloc/watch` hands out what goes in and comes out, for comparing); `lib.rs` loads imports, reading `.equ` constants from imported assembly, whole or for one file on its own (`tc -c`); `ll/` reads LLVM IR (`ir.rs`) and lowers it to the same back end (`lower.rs`) |
| `rust/tc/tests/` | Trice programs compiled and run on the bare machine (`bare.s`), and refused ones; `ll/` holds Rust programs, their pruned IR (rebuild with `ll/regenerate.sh`) and a bare-machine runtime (with `harts.s`, a second hart for tests between harts), which `ll.rs` translates and runs; `float_lib.rs` checks `lower/float.ll`'s functions against the host |
| `rust/tryst/src/` | the Tryst compiler: `lex`, `parse` (into `syntax`), `load` (files, `mod`s and the crates `--crate` names), `resolve` (names; `resolve/generics` for type parameters, `Self` and projections, `resolve/impls` for `impl` blocks), `types` (types and layouts), `check/` (types of expressions, `item`, `pattern`, `place`, `call` for uses of items that may be generic, `infer` for type arguments per use, `traits` for bounds and impls, `derive`, `method` for what `x.m()` finds, `try_let` for `?`, `if let`, `while let` and `let .. else`, `atomic` for the atomic builtins and their `Order`s, `closure` for closures, what they capture, `Fn` bounds and calls of values, `drop` for `Drop` impls, `heap_place` for places in a `Vec`, `String` or `Box`, `memory` for the builtins that move values through pointers, `format` for the format forms), `consts`, `exhaust` (match and `let` coverage, `usefulness`), `flow` and `flow/lower` (the control-flow graph that `moves` and `exclusive`, the move and exclusivity checkers, read; `moves/drops` for what is dropped where, which lowering only writes down; `flow/lower/keep` for what an expression keeps borrowed while its later parts run), `walk` (the shared expression walk, and a rewriting one), `cases` (with `TRYST_CASES=DIR` set, keeps every program compiled, for comparing another compiler with this one), `strip` (a build without `--checks`: its debug asserts, once checked, taken out before lowering), `lower/` (to the Trice back end: `mono` for the instances of generic code and closures' code, and their symbols, `expr`, `call`, `closure` for a closure's value and calls of values, `matching`, `compare` for derived comparisons, `atomic` for the atomics' suffixes and fences, `place`, `aggregate`, `dword`, `primitive` for the methods on integers, `drop` for each type's drop function and the flags, `memory` and `format` for the builtins and forms of those names), `emit`, `emit/statics` and `emit/map` (assembly text, static data, the test runner, the bare machine's memory map; a server section's output: no start code, every symbol under its prefix, a root `pub fn` an entry), `error`; `prelude.tst` and the files of `library/` (`heap`, the allocator; `vec`, `boxed`, `string`, `sort`, `map`, `show`, `float_text`) are the prelude (tryst.md sections 17, 30 and 31), one module the loader adds last; `start_heap.s` and `start_write.s` (`tryst_brk`, `tryst_write`) go only into a bare-machine program that calls them; `start.s` is the bare-machine start code (`_start`, `putc`, `tryst_panic`) that `compile` and the command link in |
| `rust/tryst/tests/` | Tryst programs compiled and run on the bare machine, and refused ones (`run`, `check`, `borrows`, `borrow_holding`: slices held in structs, enums and tuples, where such values may go and what they keep borrowed, `borrow_holding_review`: held borrows that would outlive or alias their source, `borrow_holding_writes`: one written into a caller's or maker's place by generic code, a value called or a closure, tracked at the call, `exhaust`, `aggregates`, `resolve`, `parse_review`, `parse_generic`: stage 2's syntax, `parse_closures`: stage 3's syntax (closures, `Fn` bounds, `for inout`), `crates`: crates named to the compiler, their symbols, and one that is not named, `section`: a server section's symbols, entries, extern names, and one assembled inside a host program, `extern_static`: `extern static`, `test_runner`, `debug_assert`: debug asserts run with `--checks`, in a test image and in a section, checked in every build and nothing of them in one without checks, `traits`: generic code, traits and derive in the checker, `options`: `Option`, `Result`, `?`, `if let` and `while let`, `let_else`: `let .. else`, and `let` with any pattern, `guards`: match guards, against the same as `if`s, and what one may not touch, `closures_check`: closures in the checker, `closures_run`: closures compiled and run, their captures and calls through generic code, `iteration`: `for` over slices, `for inout` and the borrow each holds for the loop, `for` over iterators, the prelude's iterators and adapters, and the slice, `Option` and `Result` methods that take closures, `reached_statics`: a crate's static is emitted only where emitted code names it, a section without its test disk, the program's own always kept, `doc_examples`: each complete program of tryst.md sections 24 to 31 compiles and runs to the value its text implies, `atomics`: the atomic builtins, an `Order` instanced per value, `UnsafeCell` and `AtomicWord`, `order_params`: `Order` parameters behind an associated type and as a receiver, `big_statics`: statics of zeros reserved, and constant offsets into them past an immediate's reach, `stack_guard`: the boot page against frames of a page or more, and frames past an immediate's reach, `limits`: the largest type, frame and statics, `cases`: what `TRYST_CASES` keeps, `deep`: 1,000-level expressions on the compiler's 8 MB thread (#164), `jump_tables`: which `match` on a number takes one, and that every value finds its arm, `machine`: `builtin::csrr`, and that every access through a raw pointer is made, in order, `one_word`: a `Copy` struct of one word, in registers and in memory, against one of two fields, `missing`: what Tryst lacks, refused by name, `recursive_types`: types that reach themselves through a generic pointer, and ones that grow without end, `inline_labels`: copies inside copies keep their labels apart, `inlining`: which calls get a copy of their callee (a bounds-checked read and a chain of them do, a recursive or large callee does not) and an instance every caller copied left out, `tail_calls`: which calls are jumps to the callee (a returned call in a function with nothing in memory) and which stay calls, and that they return to the right caller, `names`: a keyword where a name goes, and a program's own `Order`, `Sync` or `prelude::` path told from the prelude's, `drops_check` and `drops_run`: what is dropped, where and in what order, `heap`: the allocator, `memory`: the builtins under it, `vec`, `boxed`, `string`, `sort`, `map`, `format`: the library's types and forms, `whole`: one program that uses them together, `views`: what a view leads to stays borrowed however it is written, `block_moves`: what a block's value moves out, `impl_self_type`, `never_operands`, `br3_assert_path`); `trynum.rs` and `trynum/` prove stage 1 on trynum's behaviour: its model tests, `floats.txt` and a `Float`'s text in Tryst, with `common/` running images |
| `rust/core/src/accel.rs` | what a JIT plugs into: the `Accelerator` trait, generic over the memory; `JitMemory`, what a memory gives compiled code (its RAM pages, its part of a hart's view of memory); and the narrow access compiled code has to a hart |
| `rust/parallel/` | parallel mode (`run --threads`, #114), a crate of its own so the core's codegen units do not move with it: `src/lib.rs` the machine whose harts run on host threads, starts, stops, the halt and the report, the device thread (timed completions, the link's look, hot-plug, starting harts) and `run_with`, the console's hook (`Tend`: the devices under the lock, a wait for the end, a stop), and each hart thread's JIT (`use_jit`), run in capped runs; `src/port.rs` the `Port`, a hart thread's `Memory` and `JitMemory`, RAM lock-free and devices under one lock, caught up to host time on each access; `src/signals.rs` each hart's lines and halt, and waking its thread; `src/tests/litmus.rs` the litmus table, run through Ports, and `src/tests/litmus/guest.rs` the same cases as guest programs, compiled on hart threads; `src/tests/mapping.rs` which Port call each ordering instruction makes, interpreted and compiled; `tests/guests.rs` guest programs, bounded in wall time, each run interpreted and compiled: counters, wake-ups (device interrupts, hot-plug events, console input), halts and stops that no schedule can change; `tests/jit.rs` compiled code on hart threads: lost tryte stores, a binary store written twice, `fence.i` after another hart's code write, a code write that keeps other harts' code from other pages, one hart against rounds mode, and the report's count of compiled instructions |
| `rust/jit/` | the JIT: hot code within a page compiled to host code with Cranelift, generic over the memory; `src/store.rs` the compiled code harts share, by physical page, modelled for Miri with stand-in blocks, and `src/code.rs` the JIT's on it (`CodeStore`; a page's module freed by its last holder); `src/lower/` the inline loads and stores per RAM layout (`tryte.rs`, `TryteRam`'s; `packed.rs`, `PackedRam`'s); `src/clif.rs` pins the IR it builds against `tests/clif/tryte.clif` and `tests/clif/packed.clif`; `tests/same.rs` checks it against the interpreter on both layouts (code that rewrites itself included, and a code write dropping only its own page's blocks), `tests/packed.rs` its lanes, page edges, epochs and code marks on `PackedRam`, `tests/port_like.rs` the same lowering on a memory that behaves as a hart thread's Port (wakes, fences in place, `fence.i` after a missed code write, a claim declining a set its page's settled count has passed, a found block in a set older than a counted write not taken though its words match, a set another hart made before an unsettled write not adopted, a `fence.i` keeping the store, a found block compiled from old words or whose code no longer fetches left to the interpreter, the host clock), `tests/asks.rs` which code it is asked for: a long run without a jump compiled in few pieces, and the code after an instruction it never runs, `tests/reuse.rs` that nothing it kept from one memory reaches another, and `tests/shared.rs` JITs sharing one store: a block compiled once and run by both, a module freed only once its last holder lets go (#206), and a set made before a write to its page neither compiled into nor run from by a JIT new to the page |
| `rust/cli/src/` | the `detrytus` command: `main.rs`, `program.rs` (loading files, linking objects, the boot ROM), `boot.s` (the boot ROM's source), `link.rs` (`link`), `disk.rs` (`--disk`), `net.rs` (`--net`, the UDP link), `live.rs` (the live console: keys, the terminal's size, and in rounds mode the wait over idle time for a key, a frame or a deadline), `pump.rs` (the I/O thread of the user and UDP links: it waits in poll(2) and announces their frames), `threads.rs` (`run --threads`, parallel mode: setup, the console's loop, the outcome), `mix.rs` (`--mix`), `profile.rs` (`--profile`), `tc.rs` (`tc`), `tryst.rs` (`tryst`), `ll.rs` (`ll`), `debug/` (engine and shell) |
| `rust/wasm/src/` | the machine as a WebAssembly module for a web page (`docs/wasm.md`); boots `rust/cli/src/boot.s` |
| `tryst/asm/` | the assembler in Tryst (stage 5): all of the Rust one but objects, listings and the linker. `source` with `text`, `token` and `names` reads source to statements, `layout` and `emit` are the two passes, with `expr`, `operands`, `pseudo`, `pointer` (`.gp`: a register's name cannot name a module), `decimal` (`.float`), `slots` (compressed instructions) and `isa`, the instruction tables; `files` is the trait the target reads files through, `fault` an error; `bare/` is the program the comparison runs, with the disk by polling |
| `rust/cli/tests/tryst_asm.rs` | that assembler, run on the bare machine, against `rust/asm` on the same sources; files of one's own through TRYST_ASM_FILES; `bare/` holds what such comparisons share: a Tryst program run on the bare machine, its input and its result on a disk |
| `tryst/compiler/back/` | the back end of the Tryst compiler in Tryst (stage 5), a crate that uses `asm` for names and text. Each file follows a part of `rust/tc/src/alloc.rs`: `ops` (the instructions, and what each does with its operands), `line` (a line as numbers, and a body), `clean`, `fold`, `flow` (blocks and what is live), `graph` (what may not share a register), `merge` (copies made one), `colour`, `spill`, `tidy`, `cold` (code that only panics), `frame` (the whole of it, `finish`), `inline` and `show` (lines as text). `tryst/compiler/bare/` is the program the comparison runs |
| `tryst/compiler/front/` | the front end of that compiler, as far as there is one: a program's files to one tree, and what each name in it stands for. `load` (the root, its `mod`s, the crates and the library, through the assembler's `Files`), `lex` and `known` (names and signs with fixed numbers), `syntax` (the tree: nodes by number, their lists in `rows`, paths in `paths`), `parse` (what all of the parser uses) with `items`, `signatures`, `types`, `blocks`, `patterns` and `exprs`, each a part of `rust/tryst/src/parse.rs`, `walk`, and `resolve` (items, `use`s and what all of it keeps) with `defs` (what it finds), `lookup` (a path), `generics`, `impls`, `bodies`, `binders` (patterns) and `symbols`, which are `rust/tryst/src/resolve.rs` and `resolve/`. `bare/front.tst` is the program the comparison runs, `bare/programs.tst` the part of it that loads whole programs, resolves them and checks their types, `bare/names.tst` and `bare/types.tst` write what those find, and `bare/tokens.tst` and `bare/tree.tst` write tokens and a tree as Rust's `{:?}` does |
| `tryst/compiler/check/` | the checker of that compiler, as far as there is one: types, constants and what items are made of. `checker` (what it keeps, and the order of it all), `table` (types by number) with `index`, `written` (a type as the program writes it), `names` (a type as an error shows it), `constants` with `exprs` (the expressions one may be) and `consts` (what an operator gives), `derives`, `impls` (which `impl` a type has, and its associated types), `infer` (type arguments), `bounds` (whether a type meets them), `fns` (`Fn` bounds), `drops` (`impl Drop`), `signatures` (what a function takes and gives), `agree` (an `impl`'s against its trait's), and what is asked of a type: `search`, `inside` (whether it contains itself) and `sizes`. They follow `rust/tryst/src/check/` and `types.rs` |
| `rust/cli/tests/tryst_tryst.rs` | that back end, run on the bare machine, against `rust/tc`'s on the same functions, which `compile_watched` hands out (`rust/tc/src/alloc/watch.rs`); `back.tst` is its sample, `random/` writes random functions. In release, every program `TRYST_CASES` kept, the large ones and more random ones |
| `rust/cli/tests/tryst_front.rs` | that front end, run on the bare machine, against `rust/tryst`'s: tokens, trees, walks and refusals. `front.tst` has each kind of node, `front_refused.txt` a refused source on each line; `front/programs.rs` has the programs of several files and crates, with a small library but in release, and `front/names.rs` writes what their names stand for. `front/names.txt` has a program on each line, of one or more files, that resolves or is refused: a new rule gets a line there. `front/types.rs` compares types, constants and signatures, and `front/types.txt` is its list. In release, every program `TRYST_CASES` kept, the Tryst of this repository (or that in SOURCES), and good programs broken in one place or with one name in another's |
| `rust/cli/tests/golden/` | recorded transcripts of the command's output |
| `rust/cli/tests/pace.rs` | idle time: paced, as the web page does, or waited for in real time, as a live console does (the link's looks included), on both RAM layouts |
| `rust/cli/tests/idle_key.rs`, `idle_plug.rs`, `idle_wake.rs` | in real time, a key fed or a hot-plug change due while every hart waits wakes a hart in that round, and the machine is then not idle, even if the woken hart stops and goes or waits again at once |
| `rust/cli/tests/lockstep.rs` | one hart running among waiting ones: batched rounds, interpreted and compiled, against single rounds; on `PackedRam` too, interpreted and compiled, against `TryteRam` |
| `rust/cli/tests/threads.rs` | `run --threads`, bounded in wall time: every example against rounds mode, with the JIT and without, schedule-free; every hart stopped (status 124), `--input` closed after its bytes, `--stats`' harts |
| `rust/cli/tests/reservations.rs` | reservations where isa.md 7.9 leaves a choice, which the conformance suite cannot hold: a failing `sc` never faults, and where the two RAM layouts part |
| `rust/conformance/` | the conformance runner (tests only), every case on both RAM layouts |
| `conformance/` | the conformance suite |
| `examples/` | runnable assembly programs |

One concern per file. If a module's job needs an "and" to describe, it
wants splitting.

## The spec and the code move together

`docs/isa.md` and `rust/core/src/isa.rs` describe the same instruction
set. `rust/core/tests/spec_sync.rs` parses the spec's opcode, truth
table and CSR tables and fails if the code disagrees. So:

- A change to an encoding, opcode, CSR number or table value changes
  **both** files in the same commit.
- Bump the version line at the top of `docs/isa.md` when the spec's
  meaning changes, and record why in CONTEXT.md.
- Spec decisions belong to the project owner. Propose them; do not make
  them silently in code.

### Adding an instruction

1. Specify it in `docs/isa.md`: opcode, format, semantics.
2. Add a `Kind` variant and its row to `OPS` in `isa.rs`, with its
   operand syntax letters.
3. Give it its behaviour in `hart.rs` (or `privileged.rs`). An
   instruction with none falls through to `Stop::Unsupported`, so a
   forgotten one fails loudly.
4. If it uses a new operand letter, teach `rust/asm/src/operands.rs` to
   set it and `disasm.rs` to render it.
5. Add conformance cases for its semantics and its illegal forms, and a
   unit test for its encoding.

## Conventions

- **Values are integers in balanced range**, not trit lists: `i64` for
  words, `i128` for products and assembler expressions. Use the helpers
  in `trits.rs` (`low`, `field`, `split_high`, `set_trit`, `wrap`,
  `pow3`) rather than re-deriving the arithmetic.
- **Memory layout is centred**: a word at address `a` covers `a-1`,
  `a`, `a+1`. So are pages and tables. Do not "fix" this to start-based;
  CONTEXT.md explains it.
- **The core has no dependencies**; tests may have some (`toml`).
- **Name constants** that come from the spec instead of writing raw
  numbers (`TRYTE_MOD`, not `19683`).
- **Unimplemented features fail loudly.** If the machine meets
  something the spec defines but the code does not implement yet, stop
  with `Stop::Unsupported` and a clear message. Never approximate.
- **Output is part of the interface.** Messages, listings and debugger
  output are held to recorded transcripts; change them deliberately.
- **Comments explain why**, not what.
- **No em-dashes or double hyphens in prose**: comments, docs, commit
  messages. Use commas, colons or parentheses.
- **Keep it simple.** No dependencies without a strong reason. Add
  indirection only when a second user of it exists.

## Tests

When you change the ISA tables, the decoder, the machine's semantics,
or the assembler's layout or encoding, add a test rather than checking
by hand:

- **Behaviour a program can observe** (results, traps, paging, the
  console, how the assembler lays out or rejects a program) is a case in
  [`conformance/`](conformance/README.md). The format is checked
  strictly, so a misspelt expectation fails rather than passing.
- **The command's output** (listings, messages, run output, debugger
  sessions) is held to the transcripts in `rust/cli/tests/golden/`.
  After a deliberate change, run `DETRYTUS_UPDATE_GOLDEN=1 cargo test -p
  detrytus-cli --test golden` and review the diff before committing it.
- **What the assembler reads or gives** changes in `tryst/asm/` in the
  same pull request, as far as that has got: `tryst_asm.rs` compares the
  two, on every case of `golden/asm.toml` from standard input too. A new
  instruction, register or CSR goes in both `isa.rs` and `isa.tst`; a new
  form of operand needs a case there, in `fitting`.
- **What the back end makes of a function** changes in
  `rust/tc/src/alloc.rs` and in `tryst/compiler/back/` in the same pull
  request: `tryst_tryst.rs` compares the two, line for line. A new
  instruction goes in `ops.tst` too, if Tryst's lowering writes it.
- **What the lexer or the parser takes, makes or refuses** changes in
  `rust/tryst/src/` and in `tryst/compiler/front/` in the same pull
  request: `tryst_front.rs` compares the two. New syntax goes in
  `front.tst`, and a new refusal in `front_refused.txt`.
- **What a type may be, its size, what it derives, its bounds, a constant's
  value and a function's signature** change in `rust/tryst/src/` and in
  `tryst/compiler/check/` in the same pull request, with a case in
  `front/types.txt`. Statics, `const fn` and bodies are checked in the Rust
  alone so far.
- **Arithmetic, encoding and parsing details** get unit tests next to
  the code.

Then make sure the test can fail:

1. **Watch it fail.** Break the code your test guards and confirm the
   test goes red, then restore the code. A test never seen to fail is
   not a guard.
2. **Assert the precondition.** Check that the setup builds the
   situation the test exists for.
3. **Read registers and CSRs through their names** (`hart.reg("a1")`,
   `hart.csr("mtcause")`), not by indexing internal arrays.

## Git and pull requests

- `main` holds merged, CI-green work. Branch from it for each change
  and open a pull request; CI must be green before merge.
- Agents do not merge. The owner merges.
- Keep a pull request to its title. Revert unrelated drift rather than
  bundling it.
- Commit messages: a short imperative subject, then what changed and
  why.
- Start each new piece of work from a fresh branch off the latest
  `main`. Merged branches may be deleted automatically.

## When unsure

Ask rather than guess, especially about the spec, the direction of the
project, or anything CONTEXT.md marks as an open question.
