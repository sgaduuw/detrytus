# Tryst, a native ternary-first language: design

Status: draft for the owner's approval, 2026-12-13. The language is
**Tryst** (owner's name, 2026-12-13); sources end in `.tst` (coordinator's
proposal) and the compiler is `detrytus tryst`.

## Intent

detrytus and trylobite are far enough along that the cost of running
Rust on a ternary machine is now the main drag. rustc and LLVM think in
binary: every Rust feature arrives as `i64` limbs, `u8` strings, `usize`
fences and `Word` as a newtype over `i64`, and the `ll` translator spends
its effort making those faithful. That tax never goes away while the
source language is Rust.

The owner wants a language of the project's own: roughly Rust's feature
set and safety, with balanced ternary as its native ground, compiled
straight to detrytus. It is the language trylobite is written in, kernel
to userland, and in the end the language its own compiler is written in.

## Goals

- Rust-level safety for ordinary code: no use after free, no aliased
  mutation, no out-of-bounds access, no data races between threads, with
  `unsafe` as the marked exception.
- Rust's everyday features: structs, enums with data, `match` with
  exhaustiveness, traits with static dispatch, monomorphised generics,
  closures and iterators, `Option`/`Result`/`?`, modules, `const` and
  `static`, `Vec`/`String`/`Box`.
- Ternary-native types and operations, with no binary in the language
  itself.
- A compiler small enough for this project to build and, later, to
  self-host (trylobite roadmap milestone 4).
- Porting trylobite's 60k lines of Rust is practical, crate by crate.

## Non-goals

- Source compatibility with Rust. rustc will not read this language.
- Running Rust crates from crates.io, or C.
- `dyn Trait`, `async`, unions, procedural macros, and the other features
  trylobite's Rust subset already forbids (trylobite `docs/rust-subset.md`).
- Lifetimes, in syntax or in the checker.

## Anti-goals

These would make it a failure even if it compiled programs:

- Binary semantics leaking back in: a `u8`-shaped string, a `usize`, an
  integer type whose meaning depends on a power of two.
- A language that is Rust with the types renamed, carrying Rust's binary
  shape (byte strings, bit-flag idioms) into ternary code.
- A checker so large that the compiler stops being self-hostable.
- Losing safety on the way: code ported from Rust must not get less
  checking than rustc gave it.

## Constraints

- The compiler starts as a Rust program on the host, in this workspace
  (`rust/tryst/`), as Trice's did, and installs with `detrytus`.
- It emits detrytus code through the existing back end and follows
  `docs/abi.md`.
- The core keeps no dependencies; the compiler follows AGENTS.md (one
  concern per file, output held to transcripts, unimplemented features
  fail loudly).
- Spec decisions belong to the owner. CONTEXT.md gets an entry for this
  decision and for each later one of the same weight.
- The binary instructions (isa.md 7.6, 7.8, 7.14) may be removed later.
  Nothing in Tryst may need them; only libraries may use them.

## Decisions taken

### Safety comes from the compiler's own checker

Owner's decision (2026-12-13). The roadmap's present plan keeps host
rustc as the safety checker; a language rustc cannot read loses that, so
the compiler checks types, exhaustiveness, initialisation, moves and
borrows itself.

### References cannot be stored

Owner's decision (2026-12-13), the model of Hylo (formerly Val) and
Swift's parameter conventions rather than Rust's lifetimes:

- A parameter is passed `let` (shared, read-only borrow, the default),
  `inout` (exclusive borrow), or `sink` (ownership moves in).
- A reference cannot be stored in a struct, an enum, a `Vec` or a
  closure that outlives the call, and cannot be returned, except through
  a **projection**: an accessor whose result is a borrow of its argument,
  usable only within the expression or block that takes it (indexing a
  `Vec`, a slice of a buffer, a field through a method).
- The borrow check becomes an exclusivity check: while an `inout` borrow
  is live, nothing else may reach the same place. Borrows live for a
  call or a projection's block, so the check is local to a function.
- Slices are projections of their owner (`v[a..b]`), passed down, never
  kept.
- **Borrows are block-local** (owner's decision after the builder check,
  2026-12-13). A value that holds a borrow (an iterator, a slice, the
  result of a projection) may live in a local until the end of the block
  that made it, never in a struct field, a non-borrowing collection, an
  escaping closure, or a return. Its type is marked as borrow-holding, and
  the checker tracks it per block, still with no lifetime syntax. So
  `v.iter().map(f).sum()` and `let it = v.iter();` work as in Rust.
- **Users write projections.** A function may return a borrow of one of
  its `let` or `inout` parameters, as a projection; the caller holds it
  under the block-local rule. trylobite's ~86 functions that return
  `&`/`&mut`/`Option<&>` port to these. An `inout` projection borrows its
  source exclusively for as long as it is held.
- **Closures** that do not escape a call may capture borrows. A closure
  that is stored or returned captures by move only.

Cost, measured: 16 structs in trylobite carry a lifetime (`Parser<'a>`,
`Reader<'a>`, `Request<'a>`, the state of `find`, `grep`, `tar` and
others), 51 lifetime mentions in 60k lines. Each becomes an owned value,
or an index with the buffer passed in.

### `bool` plus `Trit`

Owner's decision (2026-12-13):

- `bool` has two values. `if`, `while` and `&&`/`||` take and give
  `bool`. Comparisons give `bool`.
- `Trit` is a primitive with values `-`, `0`, `+`. `a <=> b` gives a
  `Trit`. A `match` on a `Trit` must cover all three and compiles to one
  `br3`.
- Kleene AND and OR on trits are operators on `Trit` (`tmin`, `tmax`),
  not on `bool`.

This differs from Trice, whose `bool` is three-valued; the reason is that
an `if` there treats "unknown" as false without saying so, which a safe
language should not.

### Primitives and operations

Proposed in the conversation and not contested:

- `Trit`, `Tryte` (9 trits), `Word` (27 trits, signed), `DWord` (two
  words, for products and wide values), `Float` (the machine's ternary
  float, as trynum's).
- No `usize`: lengths, indices and sizes are `Word`.
- Trit-wise operators replace bitwise ones, as in Trice: `&` is `tmin`,
  `|` is `tmax`, unary `-` negates, `<<` and `>>` shift by trits.
- Overflow wraps, as the ISA's `wrap`. Checked and saturating forms are
  methods (`checked_add`). Test builds trap on overflow, the rule trylobite
  already uses for `Word`.
- Division by zero traps (ISA 0.16).
- Strings are trytes, not UTF-8 bytes (owner's decision, 2026-12-13): a
  non-negative tryte is a code point 0 to 9,841 on its own (ASCII, Latin,
  Greek, Cyrillic, Hebrew, Arabic and more); a negative tryte leads a
  pair of trytes for the rest of Unicode: a lead from -1 to -113, then
  a tail from 0 to 9,841 (`docs/tryst.md` section 10; two always
  suffice, so there is no three-tryte form). As with Rust's UTF-8,
  indexing is by tryte position and character boundaries are checked
  (by the string type, stage 3). Wire formats convert at the edge.

### Binary lives in libraries

`B32`, `B64`, `Octet` and the like are library types over compiler
builtins (`band`, `bor`, `bxor`, `brot`, `bpopc`, the binary loads and
stores), as trynum does today. Tryst has no binary integer type.
When the ISA drops a binary instruction, a library changes, not the
language.

### Destructors

Coordinator's call, from the builder check: types may have a destructor
(`Drop`), run when the owner goes out of scope, with drop flags for
conditional moves. Panics abort, so there is no unwinding and no drop
order on panic. The move checker and lowering carry this from stage 1;
`Box`, `Vec` and `String` need it, and trylobite has 6 `impl Drop`.
`Drop` is stage 3's, with the heap (moved from stage 2 on 2026-12-20:
nothing in stage 2's proof needs it).

### Shared mutable state

Coordinator's call, as Rust: a `static` is immutable; a mutable static is
reached only in `unsafe`. Interior mutability (`Cell`, atomics, locks) is
library types built on `unsafe` that never hand out a reference to their
inside, only copies or projections within a call. That keeps the
exclusivity check local to a function.

### `unsafe` and panics

`unsafe` blocks exist for raw pointer access, the `detrytus.*` builtins
that can break invariants, and calls into assembly. Each needs a
`SAFETY` comment, as trylobite's subset rule requires. Panics abort.

### How it is built

Owner's choice (2026-12-13): a **new front end on Trice's back end**.

- A new crate `rust/tryst/`: lexer, parser, name resolution, type and
  trait checking, exhaustiveness, the move and exclusivity checker,
  monomorphisation, lowering.
- It lowers to the virtual-register IR that `rust/tc` and `detrytus ll`
  already share (`rust/tc/src/alloc.rs`: allocation, redundancy,
  inlining, frames), so the back end and ABI are reused.
- Trice stays as it is, for the speed leaves (trylobite #225), until the
  language can take them.
- A **porting aid**: a `syn`-based translator from trylobite's Rust
  subset to Tryst does the mechanical part of each crate
  (syntax, `usize` to `Word`, `match` arms); a person does the rest in
  the same pull request. trylobite's subset checker already parses every
  file with `syn`.

Approaches considered:

| Approach | Trade-off | Outcome |
|---|---|---|
| New front end on Trice's back end | the most new code, but nothing existing breaks and the back end is proven | chosen |
| Grow Trice into it | one compiler, but Trice is C-shaped (raw pointers, three-valued `bool`, no generics) and the leaves written in it would break as it changes | rejected |
| Generate Tryst from today's Rust | fast, but the hard parts (stored references, `usize`/`u8` logic, printing) need judgment, and the result keeps Rust's shape | kept only as a porting aid |
| Stay valid Rust, rustc checks | cheap safety, but `bool`, `u8` and `usize` semantics come back | rejected (owner) |
| Rust's lifetimes | mechanical porting, but the largest checker | rejected (owner) |

Coordinator's calls on the back end and the port, from the builder
check:

- **Aggregates are lowered as `ll` lowers them:** to memory and scalars,
  with `docs/abi.md`'s layout and its rule that a struct argument is a
  pointer to a copy. `let` and `inout` parameters are pointers; `sink`
  is the struct rule. An enum's layout (tag and payload) is new: it is
  proposed as an abi.md change in its own pull request, for the owner.
- **No calls between Tryst and Rust.** A program is all one
  language. A library exists in both while any Rust program still uses
  it; Tryst's copy is proven by its own tests. That avoids a
  cross-language ABI for enums and strings, which differ in layout.
  Calls to and from assembly follow abi.md, as Trice's do.
- **Tests run on the emulator:** Tryst has a test attribute and
  the compiler builds a test runner image that `detrytus run` executes,
  as `rust/tc/tests/` does for Trice. Where today's host tests compare
  against host arithmetic (trynum's `float_host.rs`), the expected values
  are recorded from the Rust version once and kept as data. This is
  stage 1 infrastructure.

### Staging

Each stage pays off before the next, and each is proven by porting a
real crate and passing its tests:

1. **Core language:** primitives, functions, structs, enums, `match`,
   modules, `unsafe`, builtins, and the move and exclusivity
   checkers. Proven on trynum's behaviour: its model tests,
   `floats.txt` and `decimal.rs`, re-expressed in Tryst (its code uses
   `u8`, closures and `Option`, which come later). `binary.rs` is
   withdrawn from the proof (see stage 2).
2. **Generics and traits**, monomorphised; `Option`, `Result`, `?`.
   Proven on tryfs, ported into trylobite (the stage 2 design,
   `2026-12-20-tryst-stage-2-design.md`). trynum's `binary.rs` is not
   ported: Tryst has no binary integer type, and binary waits for the
   code that speaks an outside binary format.
3. **Closures, iterators, `Drop`, `Vec`/`String`/`Box`**, a heap through
   trystd. Proven on a server (fsd).
4. **Kernel features:** `no_std` equivalents, named sections, signed
   pointers, the remaining `detrytus.*` builtins. Proven on the kernel.
5. **The compiler in itself**, to a fixed point, then in the guest:
   trylobite roadmap milestone 4, stages 3 and 4.

### What changes in trylobite

- `docs/roadmap.md`: "Rust stays, for its safety" and milestone 4 are
  rewritten for Tryst; the open question on a borrow checker is
  answered. A CONTEXT.md entry records why.
- `docs/rust-subset.md` stays in force for code still in Rust. Its rule
  names stay the contract its section "Towards the compiler's front end"
  promised; Tryst's diagnostics reuse them where they apply.
- The #210 migration (#223 programs, #224 kernel) continues: it makes
  the Rust ternary-shaped, which is what the porting aid needs.

## Left to the builder

- Concrete syntax, within: Rust-like, so trylobite's authors and the
  porting aid have little distance to cover.
- The standard library's shape (what of trystd and trynum becomes the
  language's own library).
- How threads are made safe (a `Send`-like marker or a narrower rule),
  as long as data races stay impossible outside `unsafe`.
- Diagnostics, the module and package system, and the build interface,
  within AGENTS.md.
- Tryst's own specification document (`docs/tryst.md`), which
  this design is the input to.
