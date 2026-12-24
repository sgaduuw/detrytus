# Tryst stage 4: the kernel

Status: design agreed with the owner, 2026-12-24: option A in each of the
four decisions below. Input to two plans, one for each part. Builds on
the language design
(`2026-12-13-native-language-design.md`, "Staging", stage 4), the stage
3 design (`2026-12-21-tryst-stage-3-design.md`), `docs/tryst.md`, and
trylobite's roadmap, milestone 4 (trylobite#214).

## Intent

Stage 3 made trylobite's servers Tryst. Stage 4 makes its kernel Tryst:
the crate `kernel/rust/trykern`, 24 files and 6,066 lines (`wc -l`,
trylobite `4fd9c5c`), which the assembly kernel enters at 16 functions.

What success looks like: the guest boots and passes its whole suite with
a kernel whose compiled part is Tryst, all but the entropy pool (decision
3), no slower than today's, and the Rust it replaces is gone.

## What the kernel needs that Tryst lacks

The language design named four features: `no_std` equivalents, which came
with `--section`, named sections, signed pointers and the remaining
builtins. Each was tried on the compiler at
`027d205` with kernel-shaped code. Most of it works already.

| Need | Today | Stage 4 |
|------|-------|---------|
| Addresses below 0 | work: a pointer is a word, and cast to one it compares and offsets signed | nothing to add |
| The host's data and labels (`extern static`, `builtin::addr`) | work | nothing to add |
| Entries the assembly calls | work: a section's root `pub fn` | nothing to add |
| Device registers | each `*p` of a word or a tryte is one load or store, in order, an unused one included; tryst.md does not promise it | promise it, and test it |
| Reading a CSR | `unknown builtin builtin::csrr` | `builtin::csrr` |
| Writable statics | `--section` puts them among the code, and the kernel's code pages are read and execute only | nothing: the kernel's globals are in `kernel/data.s`, and stay there |
| The system call table (70 entries) | function pointers are refused, and a `match` is a chain of tests | decision 1 |
| `Proc`, a struct of one word | kept in memory and reloaded at each use | decision 2 |

The kernel's Rust uses no fence, no atomic and no inline assembly, and
writes no CSR: those stay in the assembly, with the lock, the traps and
the context switch. So Tryst gets none of them here.

What it does use that Tryst refuses has a plain rewriting, and needs no
feature. The main ones:

- match guards, `let else`, and an `if` with a `let` inside: a `match`;
- functions that return `impl Iterator`: a named iterator, or a closure
  passed down;
- `-> !`: a call, then `loop {}`;
- constant structs and arrays: read-only `static`s;
- compile-time asserts: `.assert` in the assembly;
- comparing and offsetting raw pointers: casts to `Word`;
- `macro_rules!` for the globals: functions.

## Evidence: a trial

`rk_pick` and `rk_requeue`, the scheduler's hot path, were written in
Tryst and put into a scratch copy of the kernel beside the Rust, which
kept everything else. A `csrr` builtin was imitated by replacing a call
in the output. `tools/benchmark.py`, one hart, detrytus `027d205`:

| Kernel | Steps | Against today |
|--------|------:|--------------:|
| today's | 155,123,003 | |
| the two in Tryst, `Proc` a struct | 151,831,357 | 2.1% fewer |
| the two in Tryst, a bare `Word` for `Proc` | 150,952,197 | 2.7% fewer |

The benchmark's output was the same in all three. What this shows, and
does not:

- Rust and Tryst can share the kernel while the port goes on.
- The gain is plausible for the rest too: the Rust spends instructions
  on keeping 32-bit binary arithmetic faithful, and Tryst has none. It
  is not measured beyond these two functions.
- The full suite was not run on the trial kernels.

Room is not a constraint. The kernel's code takes 44,492 of its 117,854
trytes (`tools/room.py`).

## The owner's decisions

Each was settled as A. The others are kept for the reasons against them.

### 1. How a system call finds its routine

A `match` of 70 arms compiles to 70 tests, two instructions each: about
140 for the last call, where the Rust's table takes a few.

- **A. The compiler turns a dense `match` on a `Word` into a jump
  table** (chosen, the long-lived fix). No new syntax. A server
  gains too once its chain of `if`s on the operation is a `match`; none
  is today. The back end has to learn a branch with many targets.
- **B. The table stays in assembly**, in `kernel/syscall.s`, one label a
  call. Quick, and no compiler work; but the list of calls and their
  routines are then in two languages, with nothing checking one against
  the other.
- **C. Function pointer types.** General, but `docs/tryst.md` has no
  stage for them, and the stack check (`tools/server.py`) can only take
  a call through one as reaching every function in a table.

### 2. A struct of one word

A struct is passed by its address (abi.md 2.2, tryst.md section 7). For
`Proc`, a record's address with methods, that costs a store and a load
at each use: 0.6% of the benchmark's steps, for two functions.

- **A. A `Copy` struct whose only field is a `Word` or a raw pointer is
  passed, returned and held as that word** (chosen, the long-lived fix).
  It makes wrapping a word in a type free wherever the value travels
  alone. It changes the ABI, so it comes with a version bump, and every
  section and program is rebuilt. `Copy` matters: a type with an
  `UnsafeCell` is not `Copy`, and its address must stay its own. An
  `inout` one is still passed by address. The rule's edges:
  - It looks at the type with its generics filled in, and through a
    field that is itself such a struct.
  - It holds for closures' parameters and for `extern fn`s too, whose
    other side has to agree.
  - An `Option` of one is still an enum, in memory.
  - `builtin::addr` of a `let` parameter of such a type gives the
    address of the callee's own copy, no longer the caller's place.
    tryst.md has to say so, and existing uses have to be looked for.
- **B. Leave it, and port with the struct.** The trial says that is
  still faster than the Rust.
- **C. Use a bare `Word` in the kernel.** Fastest today, and it gives up
  telling a process's record from its number, which is a mistake the
  type exists to stop.

### 3. The entropy pool's cryptography

`random.rs` (198 lines) uses the RustCrypto crates `chacha20` and
`sha2`. trylobite's rule is vetted primitives and no cryptography of its
own.

- **A. `random.rs` stays Rust for now**, the kernel's last, behind two
  functions: note an event, and give 32 random bits (chosen). `event`
  takes its source as an `i32` instead of an `i64`, by part 2's boundary
  rule. The Tryst programs `login` and `passwd` already link audited
  Rust this way. ChaCha20 and SHA-256 move once, later, together with
  what `sshd` needs, as a design of their own with published test
  vectors.
- **B. Write both in Tryst now.** The kernel is then free of Rust, at
  the price of new cryptographic code inside the kernel.

Building the kernel still needs cargo, and stage 5 cannot finish until
that later design is done.

### 4. How the port lands

- **A. A subsystem at a time** (chosen), each a trylobite PR with the
  whole suite passing, as the kernel moved from assembly to Rust. The
  trial shows the two can call each other.
- **B. All at once**, as fsd did. No temporary boundary, but one PR of
  some 5,900 lines in the part of the system where a fault is hardest to
  find.

## Part 1: the compiler (detrytus)

- **`builtin::csrr(N) -> Word`**, `N` a constant CSR number. `unsafe`,
  as tryst.md section 9 already says of builtins that reach CSRs. A
  number that is not a CSR's is an error. Two reads are never merged,
  and none is moved or dropped: the clock is read high, low, high, and
  the entropy source gives a new word each time.
- **Raw pointer accesses are promised**: tryst.md says each read or
  write of a primitive of a word or less through a raw pointer is one
  load or store, in program order, used or not. A `DWord`, a struct or
  an array is several. Tests pin it, so that a later optimisation cannot
  drop a device access.
- **The jump table** of decision 1 and **the one-word struct** of
  decision 2.

Each is proven in detrytus alone, on the bare machine.

## Part 2: the port (trylobite)

- **Where:** `tryst/kernel/`, one module per subsystem, as now. The
  constants come from the generated `layout.tst`.
- **Built** as a section, by the tool that builds the servers. Its names
  take a prefix of their own.
- **The globals stay in `kernel/data.s`**, reached as `extern static`s
  through one module of small functions, as `kdata.rs` does.
- **Order:** the plumbing with the scheduler first, since the trial
  covers it; then the modules few others call; then `ipc`, `mm` and
  `signal`; the dispatch last, when nothing it calls is Rust but
  `random`.
- **The boundary while both exist:** pointers and small non-negative
  numbers only. The Rust side holds an `i32` as its unsigned value and an
  `i64` in two registers, so a negative number or a full word would
  arrive wrong. Anything else goes through the process's record.
- **A panic** in the kernel's Tryst stops the machine with a message, as
  the Rust's does now.
- **The stack check covers the kernel.** The servers' build fails if the
  deepest chain of calls could outgrow the stack. The kernel has 2,187
  trytes set aside (`KSTACK_ROOM`) and no such check. `tools/server.py`
  has to learn four things for it:
  - a jump table's branch, which it now takes for a call through a
    pointer and refuses. It would refuse a server with one too, so this
    lands with the detrytus version that brings jump tables;
  - several entries, not one;
  - a bound for the signal code's cycle (`post`, `act_on`, `stop`,
    `stopped`), since it refuses recursion between functions;
  - the frames of the Rust that the section calls, `random`'s for good.
- **Clearing memory** stays a call to `memset` in `kernel/rt.s`, as an
  `extern fn`. `*p = [0; N]` makes its zeros on the stack first, and a
  page is nine times the kernel's stack.
- **The Rust module goes in the PR that replaces it.** The plumbing the
  others use (`word`, `kdata`, `proc`, `mem`, `trytes`, `console`) is in
  both languages until its last Rust user goes. `random.rs` keeps
  `lib.rs`, the constants and the few functions of `word.rs` it calls.

## Goals

- The compiler items of part 1, documented and tested.
- Every module of `trykern` in Tryst, but `random` and what it needs.
- The system call interface, the records and every message unchanged.

## Non-goals

- No change to what the kernel does, and no fix folded into the port: a
  bug found on the way gets an issue and its own PR.
- The assembly stays: boot, traps, context switch, lock, idle, console,
  and `rt.s`.
- No data section: nothing in the port writes a Tryst static.
- No threads in the kernel, no finer locks (trylobite#340).
- No match guards, operator traits, type aliases or function pointers.
- Nothing of stage 5.

## How each step is checked

- **Tests first.** Before a module moves, its rules are broken one by one
  in the Rust, and a rule nothing notices gets a test. The console
  server's port found 40 such rules of 77.
- **The whole suite**, on one hart and on several, as CI runs it.
- **Speed.** `make benchmark` and the steps of each system call the PR
  touches, before and after. More than 1% on the first or 10% on a call
  stops the PR for the owner's word, as in the servers' ports.
- **Size**, from `tools/room.py`, in each PR.

## Risks

- **Undefined behaviour the Rust hid.** Its unchecked arithmetic states
  bounds in comments. Each becomes a `debug_assert`, run by a kernel
  built with `--checks`.
- **Bounds checks in hot paths.** Tryst checks an index each time, and
  again for each field of one slot (detrytus#234). Measured per PR; the
  issue is worth fixing first if `ipc` shows it.
- **Walks of the process table.** An iterator gives an `Option`, so a
  call and a result in memory for each slot. The walks that run often
  (the idle check `rk_stuck`, a futex wake, a process's end) are `while`
  loops over addresses instead, as `receive`'s already is.
- **Two languages for a while.** The boundary rule above is the guard,
  and a test calls across it with the values at its edges.

## Left to the builder

- The section's prefix.
- When a `match` is dense enough for a table.
- The grouping of modules into PRs, within the order above.
