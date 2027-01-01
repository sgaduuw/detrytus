# Tryst stage 5, part 3: the compiler in Tryst

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Tryst compiler written in Tryst that gives the same assembly, warnings and errors as `detrytus tryst`, byte for byte, and compiles itself on the bare machine.

**Architecture:** The passes, their order and their rules are the Rust's. The data is not: a name is a number, a type is a number (each distinct one is held once), a table by expression or local is a `Vec`, and a finished function is text in one buffer. Files come through a trait, as in `tryst/asm`. Each pass is compared with the Rust one before the next starts, by a dump both write; from the lowering on, by the assembly.

**Tech Stack:** Tryst, in `tryst/compiler/`. Rust (no new dependencies) for the comparison and for the limits of decision 2.

**Spec:** `docs/superpowers/specs/2026-12-31-tryst-stage-5-design.md` (binding, with the amendments below), `docs/tryst.md` and `docs/abi.md`.

## What was measured for this plan

On detrytus `de1decaf`, 2027-01-01, with an allocator that counts, by the design's rules for turning bytes into trytes. `tryst/asm` is the nearest thing there is to the compiler: a program of the same kind, ported the same way.

| Input | Source lines, library included | Assembly lines | Held before lowering, M trytes | Finished lines, M trytes | Most for one function, M trytes |
|---|---:|---:|---:|---:|---:|
| `tryst/asm` | 5,569 | 36,393 | 4.3 | 2.7 | 0.4 |
| fsd with tryfs | 22,400 | 27,099 | 11.8 | 2.0 | 0.3 |
| tryfs, its tests built in | 16,900 | 174,635 | 10.8 | 9.8 | 1.9 |

- **The compiler will make about ten lines of assembly for each of its own,** as `tryst/asm` does (36,393 for 3,635). That is the design's worse case, not the kernel's two. At some 25,000 lines it makes about 250,000 (REASONED).
- **What the Rust holds for finished code can be halved.** It keeps a `String` for each line, 56 to 74 trytes a line, and at the end joins them into a second copy. The text alone is 29 to 30 (MEASURED).
- **So the compiler should fit in 50 M trytes** (REASONED): at the limits of decision 1, 24 M for the tree, 10 M for finished code and 4 M for the function at hand, before the allocator's rounding. By the Rust's own way of holding things it would be past 50 M.
- **The back end takes 71% of the time** on `tryst/asm`: 0.36 of 0.51 s. Everything before the lowering takes 9%. The whole run is 7.9 G host instructions, 218,000 for each line of assembly (MEASURED).

## For the owner to decide

Approving this plan accepts these. Each settles something the design left open, or departs from it.

1. **Limits, each checked as soon as it can be measured, on `tryst/asm` and on tryfs with its tests.** A pull request that passes one stops for the owner's word.
   - At most 900 trytes for each source line, the library's included, for everything held before the lowering. The Rust's takes 530 to 770.
   - At most 40 trytes of finished code for each line of assembly.
   - At most 4 M trytes more while one function is lowered.
   - At most 360,000 steps for each line of assembly, of which the back end 250,000. At 250,000 lines that is 90 G steps, ten minutes at 150 M a second, which is the design's goal. The assembler took one step for five host instructions, so there is room, but that ratio is not the compiler's.
2. **Two limits in both compilers, where the Rust has none or a wider one.**
   - A type's size fits a `Word`, 3,812,798,742,493 trytes. Today the limit is all of memory, twice that, which no `Word` can hold.
   - A function's frame is at most 59,049 pages, all the RAM detrytus gives by default. Today `let a: [Word; 2000000000000] = [0; 2000000000000];` keeps the compiler busy past five minutes, since it writes a store for each page of the frame (MEASURED; 200 million words give 89,445 lines).
3. **The back end goes first, before the front.** The design has the passes in the order they run. But the back end is most of the time, and time is the larger risk left. It also stands alone: it takes one function's instructions and gives its assembly, so it can be compared on every function the Rust compiles without any other pass. If it is too slow, we know after the second pull request and not the ninth.
4. **The library's files come through the files trait, not in the compiler's image.** A string cannot span lines in Tryst, and the image would need a generated file. Under test they are on the disk with the rest. Where `bin/tryst` keeps them in trylobite is part 4's to settle. `start.s` and the two pieces of start code beside it come the same way.
5. **The fixed point takes one run, not two.** If compiler 1 gives for its own source the assembly the Rust gives, then compiler 2 is compiler 1, tryte for tryte, and running it again repeats the same run. The full chain is run once by hand when part 3 ends. CI runs compiler 1 on its own source.
6. **From the pull request that lands a pass, a change to that pass is made in both compilers.** That is the design's decision 5, taken from the start and not from the fixed point. CI compares them from then on, so a change to one alone fails. Language changes that can wait should wait until Task 11 is merged.

## Global Constraints

- **The Rust is the reference.** Where the Tryst differs, the Tryst is wrong. A bug found in the Rust is fixed in both, in a pull request of its own.
- **For every input: the same assembly and the same warnings in the same order, or the same error** with its file, line and message. Left out are the host's own words for a file it cannot read, and running out of memory.
- No input panics the Tryst compiler or runs it out of stack: an expression 1,000 levels deep compiles, one of 1,001 gives the Rust's message. Out of memory is a message.
- No new optimisation, no change to the language. What the port finds missing is written down for the owner.
- No `unsafe` outside the bare test program, unless a limit cannot be met without it. Then it is brought to the owner.
- One concern per file. Each file names the Rust file it follows. A Rust file over 1,000 lines is split by what its parts do.
- Each new test is watched failing once. Each rule is broken once in the Tryst, and a break that nothing notices gets a test.
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` each run as their own command and are judged by exit status, never through a pipe. Emulator runs are bounded by `--max-steps`.
- Memory and steps are in every pull request from Task 2 on.
- No em-dashes and no double hyphens in prose. Text in the repository does not cite this plan's tasks.
- Commits end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Agents never merge and never force-push.

## How things are held

| In the Rust | In the Tryst |
|---|---|
| `String` for a name | a number in `names.tst`, as the assembler has it. Names the compiler knows go in first, so a `match` can be on them |
| `Path`, a `Vec<String>` | a number for the whole path, from a table of its own: a parent path and a name |
| `Ty`, cloned | a number: the table holds each distinct type once, so equal types have equal numbers. Substitution looks up or adds. `Var`, which inference makes, is a type like the others |
| `HashMap<ExprId, _>`, `HashMap<LocalId, _>` | a `Vec` by id, as ids are given out in order |
| other maps and sets | `Map` from the library. No place lets a `HashMap`'s order reach the output (the design, TRACED). `BTreeMap` by name is walked in the order of the text, so those places sort by text |
| `i128` | a `DWord`. No literal is past one, and constant arithmetic wraps to its type's width, which `DWord` arithmetic does of itself |
| a virtual register's name | a number. The back end goes through registers in the order their names sort as text: first virtual ones, the newest first, then `a0` to `a5`, then `t0` to `t6`. The numbers keep that order |
| a line of the back end's input, text | an operation and its operands as numbers. Text from an `asm` block stays text |
| finished code, a `String` for each line | one text for the program, and where each function starts and ends in it |
| an error's text | made where the error is found, as in the Rust |

A tree's nodes are in a `Vec` each refers to by index, or in a `Box`: Task 3 tries both on its parser and keeps the smaller.

## Files

| Under `tryst/compiler/` | Follows | Rust lines |
|---|---|---:|
| `names.tst`, `files.tst`, `fault.tst` | `error.rs`, and the assembler's files of those names | 100 |
| `back/`: reading and writing lines, clean-up, flow, colouring, folding, inlining, frame | `tc/src/alloc.rs`, `alloc/fold.rs` | 2,500 |
| `lex.tst`, `syntax.tst`, `parse/` | `lex.rs`, `syntax.rs`, `parse.rs`, `walk.rs` | 3,500 |
| `load.tst`, `resolve/` | `load.rs`, `resolve.rs`, `resolve/` | 2,600 |
| `types.tst`, `consts.tst`, `check/` | `types.rs`, `consts.rs`, `check.rs`, `check/` | 7,300 |
| `exhaust/`, `flow/`, `moves/`, `exclusive.tst`, `strip.tst` | the same names | 4,800 |
| `lower/`, `emit/` | the same names | 7,000 |
| `lib.tst` | `lib.rs`: `compile(files, root, crates, options)` | 180 |
| `bare/main.tst`, `bare/disk.tst` | the assembler's | |

On the Rust side: `rust/cli/tests/tryst_tryst.rs` compares. What it shares with `tryst_asm.rs`, the disk's layout and running a program on it, moves to a module both use.

Is anything in `tryst/asm` worth sharing (`names.tst`, `text.tst`, `bare/disk.tst`)? The third user decides: trylobite builds the two as separate programs, and the compiler can name the assembler's crate. Task 2 uses it as a crate if that needs no change to it, else copies.

## How the comparison works

**What is compared:**

- **Every source the compiler's own tests use,** some 1,150 tests, refused ones included. The tests write each source they compile to a directory through a few helpers; with `TRYST_CASES=DIR` set those keep a copy. So a new test is a new case without being listed anywhere. Each case is compiled as a program and as a test image.
- **Every Tryst program of the repository,** and by hand before each pull request those of trylobite, sections and `--checks` builds among them.
- **Broken sources:** a seeded test takes out, doubles or exchanges one token of a good program at a time, and compares the two answers.

**How a pass is compared before there is assembly.** Both write the pass's result as text, a line for each thing, in the order of the source: tokens; the tree with its ids and lines; what each name stands for; each expression's type, each call's callee and type arguments; each body's graph; what is moved and dropped where. The Rust side is in the test, over the passes' public interface. A dump is a check of a pass and no product: when the assembly covers a pass in full, its dump may go.

**What runs when:** in `cargo test`, a sample of the cases that keeps the whole test run within a minute more than today. In CI, when `tryst/compiler`, `rust/tryst` or `rust/tc/src/alloc*` changes, all of it, in a release build, and from Task 11 the compiler on its own source.

## Tasks

Each is one detrytus pull request. Tasks 2 and 3 do not depend on each other.

### Task 1: the ground

Files: `rust/tryst/src/{types,check}.rs`, `rust/tc/src/alloc.rs`, `rust/tryst/tests/`, `docs/tryst.md`, the design.

- [ ] Tests that fail today: a type one tryte past a `Word`, and one at the limit, which must work; a frame past the limit, in a second and with the function's line; the same through a generic function's instance.
- [ ] The two limits of decision 2, and `docs/tryst.md` says them.
- [ ] `TRYST_CASES`: every helper in `rust/tryst/tests` that writes a source goes through one place, which keeps a copy. A test fails if a file of tests writes sources another way.
- [ ] The comparison's shared module, with the assembler's tests moved onto it and unchanged in what they check.
- [ ] The measurements above go in the design, in place of the estimates they settle.

### Task 2: the back end

- [ ] The Rust side gives each function's instructions as they enter `alloc::inline`, `inline_candidate` and `finish`, and what comes out.
- [ ] `back/`: lines, clean-up and folding, liveness, merging copies, colouring, spilling, the frame and its probes, tail calls, cold blocks, inlining.
- [ ] The order of registers: a test in which the order of names and of numbers could differ, as past 99,999 registers.
- [ ] Compared on every function of every program and case, in release. Trice's output goes through the same back end, so its programs' functions are compared too.
- [ ] Steps and memory against decision 1, with a profile. **The owner gets the figures before Task 5 starts.**

### Task 3: names, tokens and the tree

- [ ] `lex`, with each of its errors. `syntax`, `parse`, `walk`.
- [ ] Depth: 1,000 levels in a chain, 128 nested otherwise. How much stack a level takes on the bare machine, where the stack is 4.8 M trytes.
- [ ] Compared: tokens, trees, errors. Trytes held for each source line.

### Task 4: files and names

- [ ] `load`: modules, crates, the library; the order items come in. `resolve`: paths, generics, impls, locals, captures.
- [ ] Compared: what each name stands for, the items in order, errors.

### Task 5: types and items

- [ ] The table of types, layout, `missing` and `search`, constants. `check` for items: signatures, fields, constants, statics, traits and impls, derives.
- [ ] Constants: every operator at the edges of each width, against the Rust's.
- [ ] Compared: each item's types and values, errors.

### Task 6: bodies

- [ ] `check` for bodies: inference, places, calls, methods, closures, patterns, `format`, `?`, `let .. else`, atomics, memory.
- [ ] Compared: each expression's type, callee, form and capture, errors.
- [ ] **The tree is now whole: trytes for each source line, against decision 1.**

### Task 7: `exhaust` and the graph

- [ ] `exhaust`, with its warnings and the values it names as missing. `flow`: each body's graph.
- [ ] Compared: warnings, graphs, errors.

### Task 8: moves and exclusivity

- [ ] `moves`, what is dropped where, `exclusive`, `strip`.
- [ ] Compared: drops, errors. With this, every refusal before the lowering is the same.

### Task 9: lowering, part one

- [ ] `mono`: instances, symbols and their order. Places, operators, calls, panics, control flow, `if` and loops; `emit`, statics, the memory map, start code.
- [ ] Compared: the assembly of every case these cover. The list of cases that are not yet covered is made by the test and not by hand, and is empty after Task 10.

### Task 10: lowering, part two

- [ ] Aggregates, `match` and its tables, closures, drops, `format`, `DWord`, atomics, sections, test images, `--checks`.
- [ ] Compared: everything. **Memory and steps, against all of decision 1.**

### Task 11: the fixed point

- [ ] The compiler compiles its own source on the bare machine, and the assembly equals the Rust's. Memory and time.
- [ ] By hand, once: the assembler in Tryst assembles that, the image runs as compiler 2, and its output is the same again.
- [ ] CI runs the first of these when a compiler changes.
- [ ] The figures go in the design. `docs/tryst.md`, `CONTEXT.md` and the README say that there are two compilers and how they are kept in step.

## Risks

- **Time.** 71% of it is one pass, which works on text in the Rust. Numbers should be faster, and Task 2 finds out. If it is past the limit, its profile goes to the owner with what would change it.
- **Code size.** That the compiler makes ten lines for each of its own is taken from one program. Each pull request from Task 2 on gives its own ratio. If it grows past 14, 27,000 lines of it pass the 50 M even within the other limits.
- **Order.** Wherever the Rust walks a `BTreeMap`, sorts or takes the first of several, the Tryst must choose the same. Each such place is listed in its task's pull request.
- **Refusals in code no case reaches.** There are some 400 places that make an error. Each pull request counts those in its pass that no case reaches, and adds a case or says why none can.
- **Large functions.** The Rust has functions of several hundred lines. In Tryst one such makes more than 1,000 lines of assembly, and a `br3` reaches 3,280 words. They are split as they are ported.
- **CI time.** Two thousand runs of a large program. They share a build and run side by side; the limit of a minute in `cargo test` decides the sample.

## Self-review

- Each part of the design's "Part 3" has a task: the passes (2 to 10), dumps (3 to 8), the fixed point (11). Its order of passes is changed by decision 3, its second run by decision 5.
- The goals: byte-equal output (10), equal refusals (8), 50 M trytes (decision 1, then 10 and 11), ten minutes (2, then 11).
- Left to part 4: `bin/tryst`, its library files, and everything inside trylobite.
