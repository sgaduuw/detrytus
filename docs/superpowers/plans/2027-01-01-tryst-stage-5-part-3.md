# Tryst stage 5, part 3: the compiler in Tryst

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Tryst compiler written in Tryst that gives the same assembly, warnings and errors as `detrytus tryst`, byte for byte, and compiles itself on the bare machine.

**Architecture:** The passes, their order and their rules are the Rust's. The data is not: a name is a number, a type is a number (each distinct one is held once), a table by expression or local is a `Vec`, and a finished function is text in one buffer. Files come through a trait, as in `tryst/asm`. Each pass is compared with the Rust one before the next starts, by a dump both write; from the lowering on, by the assembly.

**Tech Stack:** Tryst, in `tryst/compiler/`. Rust (no new dependencies) for the comparison and for the limits of decision 2.

**Spec:** `docs/superpowers/specs/2026-12-31-tryst-stage-5-design.md` (binding, with the amendments below), `docs/tryst.md` and `docs/abi.md`.

## What was measured for this plan

On detrytus `de1decaf`, 2027-01-01, with an allocator that counts, by the design's rules for turning bytes into trytes. `tryst/asm` is the nearest thing there is to the compiler: a program of the same kind, ported the same way. Source lines are those of the files read, where the design's table counts whole directories.

| Input | Source lines, library included | Assembly lines | Held before lowering, M trytes | Finished lines, M trytes | Most for one function, M trytes |
|---|---:|---:|---:|---:|---:|
| `tryst/asm` | 5,569 | 36,393 | 4.3 | 2.7 | 0.4 |
| fsd with tryfs | 20,492 | 27,099 | 11.8 | 2.0 | 0.3 |
| tryfs, its tests built in | 17,302 | 174,635 | 10.8 | 9.8 | 1.9 |

- **The compiler will make about ten lines of assembly for each of its own,** as `tryst/asm` does (36,393 for 3,635). That is the design's worse case, not the kernel's two. At some 25,000 lines it makes about 250,000 (REASONED).
- **What the Rust holds for finished code can be halved.** It keeps a `String` for each line, 56 to 74 trytes a line, and at the end joins them into a second copy. The text alone is 29 to 30 (MEASURED).
- **So the compiler should fit in 50 M trytes** (REASONED): at the limits of decision 1, 24 M for the tree, 9 M for finished code and 4 M for the function at hand, which is 37 M, and 44 to 46 M with what the allocator rounds up. By the Rust's own way of holding things it would be past 50 M. The margin is thin: with every limit used up, it is gone at 12 to 14 lines of assembly for each of 27,000.
- **The back end takes 71% of the time** on `tryst/asm`: 0.36 of 0.51 s. Everything before the lowering takes 9%. The whole run is 7.9 G host instructions, 217,000 for each line of assembly (MEASURED).

## For the owner to decide

Approving this plan accepts these. Each settles something the design left open, or departs from it.

1. **Limits, each checked as soon as it can be measured, on `tryst/asm` and on tryfs with its tests.** A pull request that passes one stops for the owner's word.
   - At most 900 trytes for each source line, the library's included, for everything held before the lowering. The Rust's takes 580 to 770.
   - At most 35 trytes of finished code for each line of assembly.
   - At most 4 M trytes more while one function is lowered.
   - At most 320,000 steps for each line of assembly, of which the back end 220,000. At 250,000 lines that is 80 G steps, just over nine minutes at the 144 M a second measured for the assembler; the design's goal is under ten. The assembler took one step for five host instructions, so there is room, but that ratio is not the compiler's.
2. **Six small changes to the Rust first,** so that the two can agree without numbers wider than a `DWord` or tables of Unicode. Each changes only what an absurd program gets.
   - A type's size fits a `Word`, 3,812,798,742,493 trytes. Today the limit is all of memory, twice that, which no `Word` can hold.
   - So does the address a program begins at, above its statics of zeros. Today two statics that each fit give a `tryst$program` of 6,000,004,792,812, past a `Word` (MEASURED).
   - A function's frame is at most 59,049 pages, all the RAM detrytus gives by default. Today `let a: [Word; 2000000000000] = [0; 2000000000000];` keeps the compiler busy past five minutes, since it writes a store for each page of the frame (MEASURED; 200 million words give 89,445 lines). Trice and `ll` use the same back end and get the same limit.
   - A malformed number, a float's exponent included, is `bad number` however long it is. Today it is `literal does not fit a dword` from about 39 digits on, where the Rust's own numbers end, and an exponent's error changes at 19.
   - A tuple field too large to exist is `a tuple has fewer elements than that` however large. Today it changes at the same point.
   - An error that quotes a character shows it as it is, a control character as an escape, and adds the number of one past ASCII: `unexpected character 'é' (U+00E9)`, since a no-break space looks like nothing. Today the Rust looks up in its Unicode tables whether to escape it, as it does a lone accent.
3. **The back end goes first, before the front.** The design has the passes in the order they run. But the back end is most of the time, and time is the larger risk left. It can also be compared without any other pass: a program's functions, as the Rust's lowering hands them over, go in, callees first, and their assembly comes out. If it is too slow, we know after the second pull request and not the ninth.
4. **The library's files come through the files trait, not in the compiler's image.** A string cannot span lines in Tryst, and the image would need a generated file. Under test they are on the disk with the rest. Where `bin/tryst` keeps them in trylobite is part 4's to settle. `start.s` and the two pieces of start code beside it come the same way.
5. **The fixed point takes one run, not two.** If compiler 1 gives for its own source the assembly the Rust gives, then compiler 2 is compiler 1, tryte for tryte, as long as both are given the same path, crates and options (the path is in the output). Then running it again repeats the same run. The full chain is run once by hand when part 3 ends. CI runs compiler 1 on its own source.
6. **From the pull request that lands a pass, a change to that pass is made in both compilers.** That is the design's decision 5, taken from the start and not from the fixed point. CI compares them from then on, so a change to one alone fails. Language changes that can wait should wait until Task 12 is merged.

## Global Constraints

- **The Rust is the reference.** Where the Tryst differs, the Tryst is wrong. A bug found in the Rust is fixed in both, in a pull request of its own.
- **For every input: the same assembly and the same warnings in the same order, or the same error** with its file, line and message. Left out are the host's own words for a file it cannot read, and running out of memory, which a static of 10^12 ones does in the Rust too.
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
| other maps and sets | `Map` from the library, and so are the tables by expression that hold few entries (`methods`, `calls`, `forms`, `value_calls`, `assoc_of`, `closure_locals`, `guard_names`: as a `Vec` each costs 11 trytes a source line or more). No place lets a `HashMap`'s order reach the output (the design, TRACED). `BTreeMap` by name is walked in the order of the text, so those places sort by text |
| `i128` | a `DWord`, with care at its ends. Where the Rust goes one past the largest (`hi + 1` in `usefulness.rs`) or computes with 3^54 itself (`consts.rs`), the Tryst compares, shifts and wraps with the language's own operators and `wrapping_*`. Sizes are added and multiplied checked |
| a virtual register's name | a number that keeps the order the names have as text, since that order decides which register a value gets: the lowering's own first, newest first; then `%far1`, `%far10`, `%far2` and so on; then `%spill` the same way; then `a0` to `a5`; then `t0` to `t6`. `%far` and `%spill` share one count in a function. Giving those two their order of making changed 73 lines of `tryst/asm`'s assembly (MEASURED) |
| a line of the back end's input, text | an operation and its operands as numbers. Text from an `asm` block stays text |
| finished code, a `String` for each line | one text for the program, and where each function starts and ends in it. Three places read it back: a `br3`'s reach, which functions anything names (comments count), and which pieces of start code are needed (comments do not). They scan the text, as the Rust does |
| an error's text | made where the error is found, as in the Rust |

A tree's nodes are in a `Vec` each refers to by index. In a `Box` each they would take about as much (by count, not built), could not be found by number, and a deep tree would be dropped by recursion.

## Files

| Under `tryst/compiler/` | Follows | Rust lines, without unit tests |
|---|---|---:|
| `files.tst`, `fault.tst` | `error.rs`, and the assembler's files of those names | 100 |
| `back/`: reading and writing lines, clean-up, flow, colouring, folding, inlining, frame | `tc/src/alloc.rs`, `alloc/fold.rs` | 2,500 |
| `tryst/asm/shared.tst` | a second crate root over the assembler's own files: `names`, `text`, `token`, `decimal`, `isa` | |
| `lex.tst`, `syntax.tst`, `parse/` | `lex.rs`, `syntax.rs`, `parse.rs`, `walk.rs` | 3,200 |
| `load.tst`, `resolve/` | `load.rs`, `resolve.rs`, `resolve/` | 2,600 |
| `types.tst`, `consts.tst`, `check/` | `types.rs`, `consts.rs`, `check.rs`, `check/` | 7,900 |
| `exhaust/`, `flow/`, `moves/`, `exclusive.tst`, `strip.tst` | the same names | 4,600 |
| `lower/`, `emit/` | the same names | 6,300 |
| `lib.tst` | `lib.rs`: `compile(files, root, crates, options)` | 180 |
| `bare/main.tst`, `bare/disk.tst` | the assembler's | |

On the Rust side: `rust/cli/tests/tryst_tryst.rs` compares. What it shares with `tryst_asm.rs`, the disk's layout and running a program on it, moves to a module both use.

The compiler needs three things the assembler has: a float literal's value, the names of the status registers and the names of registers. `shared.tst` lets it use those files as a crate without loading the whole assembler, which would cost some 3 M trytes. `tryst/asm` itself does not change.

## How the comparison works

**What is compared:**

- **Every source the compiler's own tests use,** refused ones included, but for the few refused before loading starts. With `TRYST_CASES=DIR` set, the compiler's entry points keep a copy of the files they read, with the crates, section and options they were given. So a new test is a new case without being listed anywhere. Tests that call the lexer on text have that text kept too. There are 3,724 cases, 3,330 of them programs (MEASURED 2027-01-01).
- **Every Tryst program of the repository,** and by hand before each pull request those of trylobite, sections and `--checks` builds among them.
- **Broken sources:** a seeded test takes out, doubles or exchanges one token of a good program at a time, and compares the two answers.

**How a pass is compared before there is assembly.** Both write the pass's result as text, a line for each thing, in the order of the source: tokens; the tree with its ids and lines; what each name stands for; each expression's type, each call's callee and type arguments; each body's graph; what is moved and dropped where. The Rust side is in the test, over the passes' public interface. The lowering and the back end have none, so there the compiler gets one hook that hands out what goes in and what comes out. A dump is a check of a pass and no product: when the assembly covers a pass in full, its dump may go.

**What runs when:** in `cargo test`, a sample of the cases that keeps the whole test run within a minute more than today. In CI, when `tryst/`, `rust/tryst`, `rust/tc`, `rust/asm` or `rust/core` changes, all of it, in a release build, and from Task 12 the compiler on its own source.

## Tasks

Each is one detrytus pull request. One whose Tryst passes 3,000 lines is split in two.

### Task 1: the ground

Files: `rust/tryst/src/{types,check,lex,parse,lib}.rs`, `emit/map.rs`, `rust/tc/src/alloc.rs`, `rust/tryst/tests/`, `docs/tryst.md`, the design.

- [x] Tests that fail today: a type one tryte past a `Word`, and one at the limit, which must work; a frame past the limit, in a second and with the function's line; the same through a generic function's instance; two statics past a `Word` together; a long malformed number, a long tuple field, a lone accent.
- [x] The changes of decision 2, and `docs/tryst.md` says the limits. The unit test that accepts a type of exactly 3^27 trytes changes with it.
- [x] `TRYST_CASES`, in the compiler's entry points and not in the tests' helpers. A test compiles some and compares what is kept.
- [x] The comparison's shared module, with the assembler's tests moved onto it and unchanged in what they check.
- [x] The measurements above go in the design, in place of the estimates they settle.

### Task 2: the back end

- [x] `bare/`. `back/` is a crate of its own, since a module is loaded from its own directory only, and it takes `names` and `text` from the assembler's crate as they are. So there is no second `names.tst`; `files.tst`, `fault.tst` and `shared.tst` wait for the first file that needs them.
- [x] The Rust's hook: a program's functions in the order they are lowered, each as it enters `alloc::inline`, `inline_candidate` and `finish`, with its calls counted, and what comes out. Inlining needs the bodies kept before, the count of copies and the count of registers, which are the program's and not the function's.
- [x] `back/`: lines, clean-up and folding, liveness, merging copies, colouring, spilling, the frame and its probes, tail calls, cold blocks, inlining.
- [x] The order of registers: a function with ten spills and one with ten far offsets, whose assembly differs if they are ordered by number.
- [x] Labels in `asm` text: nothing to do, as Tryst's lowering writes no such text.
- [x] Compared on every function of every program and case, in release: no difference in 1,758 programs, 25,059 functions, and by hand in trylobite's 90 programs, 13,560 functions. The functions of Trice's and `ll`'s tests too, but for those with instructions Tryst never writes: `ll`'s files in CI, Trice's by hand.
- [x] Steps and memory against decision 1, with a profile: 16,400 to 16,700 steps a line over each set of programs, 17,500 for `tryst/asm` and 21,900 for the back end itself, of 220,000 allowed; at most 3.7 M trytes of heap for a whole program's functions, of 4 M for one function. One function of hundreds to thousands of plain statements exceeds these limits (CONTEXT.md, "The compiler's back end in Tryst").

### Task 3: tokens and the tree

- [x] `lex`, with each of its errors. `syntax`, `parse`, `walk`.
- [x] Depth: 1,000 levels in a chain, 128 nested otherwise. How much stack a level takes on the bare machine, where the stack is 4.8 M trytes. Each later pass that recurses measures its own.
- [x] Compared: tokens, trees, errors. Trytes held for each source line.

### Task 4: files and names

- [x] `load`: modules, crates, the library; the order items come in. A pull request of its own.
- [x] `resolve`: paths, generics, impls, locals, captures.
- [x] Compared: what each name stands for, the items in order, errors. A program's own `library/vec.tst` and the library's stay apart.

### Task 5: types, constants and items

Two pull requests, in the order the checker goes. First what a type is made of, `impl`s' types and the constants; then bounds, signatures and `Drop`. Statics and `const fn` go to Task 6: the Rust checks them in one walk with the bodies, so the first of two errors depends on both.

- [x] The table of types, layout, `missing` and `search`, constants, and the part of the expression checker that constants and array lengths use. `check` for items: signatures, fields, constants, traits and impls, derives.
- [x] Constants: every operator at the edges of each width, against the Rust's.
- [x] Compared: each item's types and values. Errors only where no body has one, since the Rust checks constants and bodies in one walk.

### Task 6: bodies

- [ ] Statics, their types and values, and `const fn`.
- [ ] `check` for bodies: inference, places, calls, methods, patterns, `?`, `let .. else`.
- [ ] Compared: each expression's type, callee and form, errors. Cases with closures or what Task 7 adds are left out by the test itself.

### Task 7: closures and the rest of checking

- [ ] Closures and what they capture, `format`, atomics, memory, drops, derived methods.
- [ ] Compared: everything of checking, in every case.
- [ ] **The tree is now whole: trytes for each source line, against decision 1.**

### Task 8: `exhaust` and the graph

- [ ] `exhaust`, with its warnings and the values it names as missing. `flow`: each body's graph.
- [ ] Compared: warnings, graphs, errors. A `DWord` matched at both its ends.

### Task 9: moves and exclusivity

- [ ] `moves`, what is dropped where, `exclusive`, `strip`.
- [ ] Which of several moved parts is named first: by local, then by field as text, so `.10` before `.2`.
- [ ] Compared: drops, errors. With this, every refusal before the lowering is the same.

### Task 10: lowering, part one

- [ ] `mono`: instances, symbols and their order. Places, operators, calls, panics, control flow, `if` and loops; `emit`, statics, the memory map, start code.
- [ ] Compared: the assembly of every case these cover. The list of cases that are not yet covered is made by the test and not by hand, and is empty after Task 11.

### Task 11: lowering, part two

- [ ] Aggregates, `match` and its tables, closures, drops, `format`, `DWord`, atomics, sections, test images, `--checks`.
- [ ] Compared: everything. **Memory and steps, against all of decision 1.**

### Task 12: the fixed point

- [ ] The compiler compiles its own source on the bare machine, and the assembly equals the Rust's. Memory and time.
- [ ] By hand, once: the assembler in Tryst assembles that, the image runs as compiler 2, and its output is the same again.
- [ ] CI runs the first of these when a compiler changes.
- [ ] The figures go in the design. `docs/tryst.md`, `CONTEXT.md` and the README say that there are two compilers and how they are kept in step.

## Risks

- **Time.** 71% of it is one pass, which works on text in the Rust. Numbers should be faster, and Task 2 finds out. If it is past the limit, its profile goes to the owner with what would change it.
- **Code size.** That the compiler makes ten lines for each of its own is taken from one program. Each pull request from Task 2 on gives its own ratio. At 12 to 14 the 50 M is passed even within the other limits, so this is the closest risk. The owner hears of it as soon as the ratio says so.
- **Order.** Wherever the Rust walks a `BTreeMap`, sorts or takes the first of several, the Tryst must choose the same. Each such place is listed in its task's pull request.
- **Refusals in code no case reaches.** There are some 400 places that make an error. Each pull request counts those in its pass that no case reaches, and adds a case or says why none can.
- **Large functions.** The Rust has functions of several hundred lines. In Tryst one such makes more than 1,000 lines of assembly, and a `br3` reaches 3,280 words. They are split as they are ported.
- **CI time.** Some 3,700 runs of a large program. They share a build and run side by side; the limit of a minute in `cargo test` decides the sample.

## Self-review

- Each part of the design's "Part 3" has a task: the passes (2 to 11), dumps (3 to 9), the fixed point (12). Its order of passes is changed by decision 3, its second run by decision 5.
- The goals: byte-equal output (11), equal refusals (9), 50 M trytes (decision 1, then 7, 11 and 12), ten minutes (2, then 12).
- Left to part 4: `bin/tryst`, its library files, and everything inside trylobite.
