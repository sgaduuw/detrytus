# Tryst stage 2: generics, traits, and the first port

Status: design agreed with the owner, 2026-12-20. Input to a plan.
Builds on the language design
(`2026-12-13-native-language-design.md`, "Staging", stage 2), the
stage 1 specification (`docs/tryst.md`, version 0.2), and trylobite's
roadmap, milestone 4 (trylobite#214).

## Intent

Stage 1 gave Tryst its core language and proved it on trynum's
behaviour, re-expressed as tests inside detrytus. Stage 2 adds what
reusable code needs: generics and traits, and with them `Option`,
`Result` and `?`. It also makes the first real port: Tryst code lands
in trylobite, beside the Rust it will one day replace.

Why now: work elsewhere is waiting on Tryst. detrytus#116 (word atomics)
was moved to Tryst and put on hold for it, and #164 (deep expressions
overflow the compiler's stack) was always stage 2's. The owner has put
trylobite's Rust work on hold (the trynum migration #223 and #224, the
assembly servers #226), so a port into trylobite does not collide with
moving Rust.

What success looks like: tryfs is Tryst, in trylobite, built by
`detrytus tryst` from the Makefile, and its tests pass on the emulator
with the same cases the Rust crate passes on the host. `AtomicWord` works on the machine's own word.
Nothing in trylobite's Rust changes.

## Goals

- Generics, monomorphised, on functions, structs, enums and `impl`s.
- Traits: methods, default bodies, bounds, `where` clauses, associated
  types (`type`, reserved by stage 1).
- `#[derive]` for `Copy`, `Clone`, `Eq` and `Ord` (equality and
  ordering) on structs and enums, and user `Copy` types with it.
- `Option` and `Result` as ordinary generic enums in Tryst's library,
  `?` on both, and `if let` and `while let`.
- What the port needs that stage 1 left out (tryst.md 12): tuples,
  functions that return a projection (`from`, tryst.md 12.1), methods
  on primitives (`checked_add` and the like, returning `Option`), and
  overflow traps in test builds.
- #164: deep expressions do not overflow the compiler's stack.
- The memory map that stage 1's 32.8k-tryte room deferred (detrytus
  CONTEXT, "Tryst stage 1's open items, settled", Deferred), at least
  far enough for each ported test file to run as a single image with
  its in-memory disk (up to about 4.8M trytes for a 243-block disk).
- #116's builtins: `lr`, `sc`, `cas` and the AMOs on a word in memory,
  with the ordering as a constant argument, and `AtomicWord` in the
  library, lock-free for every operation and ordering.
- A narrow thread-safety rule (below).
- The first port, into trylobite (below).

## Non-goals

- No operator traits. Operators stay on primitives; library types get
  methods (`B32::band`). Nothing in the proof needs `+` on a library
  type, and it keeps the design's rule that binary operations are
  "builtins, never operators".
- No `dyn`, no macros, no closures or iterators, no heap (`Vec`,
  `String`, `Box`): `dyn` is not planned, macros are a later decision,
  and the rest are stage 3.
- No `Send`. Moving a value into another thread needs closures and
  `spawn`, which are stage 3; stage 3 chooses between a hand-written
  marker and an auto trait.
- No `Drop`. tryst.md 12 placed it in stage 2, but nothing in the proof
  needs it and it belongs with the heap: it moves to stage 3, and
  tryst.md 12 says so.
- No port of trynum, and no `B32` or `B64` (owner, 2026-12-20).
  trynum's number types are Tryst's primitives, and `checked_*` comes
  with them as methods, so it has nothing left to port. Binary belongs
  only where code speaks an outside binary format (SHA-256 and the
  curve arithmetic in trycrypto and tryssh, the wire formats in ipd and
  trystd's `net` and `io`), and those move in stage 3 or later.
  `binary.rs` waits for them; the language design's "proven on
  trynum's `binary.rs`" is withdrawn.
- No way for one Tryst crate to use another yet: tryfs is the only
  crate, and what it needs beyond itself comes from the library that
  ships with the compiler. It is settled when a second crate moves.
- No bridge between Rust and Tryst. Rust cannot call Tryst: Rust passes
  a `Word` as an `i64` in two registers, Tryst as one word in one
  register, and a bridge would be thrown away once everything is Tryst.
- trylobite's Rust crates do not change, and nothing switches over to
  the Tryst versions yet.
- The deferred performance items (aggregate copies, enum jump tables,
  far `br3` arms) are not stage 2's goals. They may be done where the
  port shows they matter.

## Anti-goals

- Binary coming back into the language: no binary integer type, no
  binary operators, no `usize`.
- Lifetimes, or any stored reference. Generics must not open a way to
  store a borrow (a `T` instantiated with a borrow, an `Option` holding
  one).
- A port that passes by rewriting the tests until they are easy. The
  Tryst tests run the Rust tests' cases, value for value.
- Approximation: what stage 2 does not have is refused with an error
  that names it, as stage 1 does.

## Constraints

- AGENTS.md of both repositories: no em-dashes or double hyphens in
  prose, the core has no dependencies, output is part of the interface,
  each check judged by its exit status.
- The compiler stays a Rust program in `rust/tryst/` on Trice's back
  end (`detrytus_tc::alloc`), and the language keeps its stage 1
  syntax decisions (tryst.md 12.1): generics in square brackets
  (`Option[V]`), no `&` in types, `from` for projections.
- The ABI is `docs/abi.md` (version 0.3). A monomorphised function is
  an ordinary function under it; a change to the ABI is a version bump
  with a CONTEXT entry.
- trylobite builds against the detrytus it pins (`detrytus.rev`), so
  the trylobite port lands after the compiler PRs merge and the pin
  moves.
- Spec decisions are the owner's. This document records the ones made;
  the plan proposes, rather than settles, anything new of that weight.

## Approaches considered

How stage 2 is proven:

1. **Tryst crates beside the Rust ones, in trylobite (chosen).** The
   Tryst versions live in a `tryst/` tree, are built by `detrytus tryst`,
   and pass the Rust crates' test cases on the emulator. The Rust copies
   stay until their last Rust user has moved. A real port with no
   switch-over and no bridge.
2. **Rust calls into Tryst.** The Tryst crate replaces the Rust one at
   once, but it needs a calling bridge and an `ll` change for the
   `Word` mismatch: work thrown away later.
3. **Top down, a whole program first.** Nothing calls a program, so no
   bridge, but every trylobite program needs the heap and closures, so
   this waits for stage 3.
4. **Inside detrytus again, as stage 1.** The first option on the table
   while trylobite's Rust was moving; the owner put that work on hold,
   which removed the reason for it.

## How it works, as decided

### Generics and monomorphisation

The checker works on generic functions as written: a body is checked
once, against its bounds, not once per instantiation. Instantiation
happens only at lowering, which emits one function per set of type
arguments, named so the assembly stays readable. This order is a
constraint, not a detail: it is what keeps the later extensions cheap
(operator traits as calls to trait methods, `dyn` as a second way to
lower the same checked call, `Send` as a check on the same types).

A type parameter may be any type that is not a borrow. A borrow is
still only a parameter mode, never a type argument, so `Option[T]`
cannot hold one.

### Traits

A trait has methods (with or without default bodies) and associated
types. `impl Trait for Type` and generic `impl`s. Method calls resolve
statically. Coherence is simple: an `impl` lives in the module of the
trait or of the type (the builder may tighten this).

### `Option`, `Result`, `?`

Library enums, not compiler magic, in a library that ships with the
compiler and is in scope in every program (a prelude). `?` on a
`Result` returns the `Err` early (no conversion trait); on an `Option`,
`None`.

### Projections

`fn words(self) -> [Word] from self` returns a block-local borrow of
`self`, shared or exclusive as `self` is (tryst.md 12.1). The result
cannot be stored, so the existing exclusivity checker treats it as a
borrow of the named parameter for as long as it lives.

### Atomics (detrytus#116)

- Builtins on a word-aligned word in memory, one instruction each:
  `lr`, `sc`, `cas`, `amoswap`, `amoadd`, `amomin`, `amomax`,
  `amotlut` (with a constant table). The ordering is a constant
  argument mapped onto `aq`/`rl`: Relaxed none, Acquire `.aq`, Release
  `.rl`, AcqRel and SeqCst `.aqrl`. Loads and stores with an ordering
  get the fences #116's recon lists.
- The back end learns their register effects (`alloc.rs`'s `effects()`
  has no arm for them today), and load reuse does not cross an AMO or a
  fence.
- `AtomicWord` in the library wraps a word in a compiler-known cell
  type whose contents may change under a shared borrow (an
  `UnsafeCell`, so the compiler never assumes a shared borrow's
  contents stay fixed). This needs taking the address of a place, in
  `unsafe`, which tryst.md 12 lists as missing.

### Thread safety

The owner's rule: a `static` reachable from more than one thread must
have a type marked `Sync`, by `unsafe impl Sync for T`, as in Rust.
Concretely (the builder's proposal, for the owner to confirm in the
plan): a type that contains the cell type or a raw pointer, directly or
through its fields, is not `Sync` unless it is marked; every other type
is. A non-`mut` `static` of a type that is not `Sync` is refused;
`static mut` stays reachable only in `unsafe`. With no stored
references and no closures, statics are the only way threads share
data in stage 2, so this rule is enough to keep data races out of safe
code.

### The port, in trylobite

- A new `tryst/` tree, one directory per Tryst crate. Stage 2 has
  one, **tryfs**, ported whole as far as it needs no heap (owner,
  2026-12-20): `fs.rs` with the modules built on it (`tree`, `data`,
  `inline`, `key`, `node`, `extent`, `consts`, `sum`, `ops`), the
  `Store` trait, and an in-memory store for the tests.
  - **The in-memory store** replaces `mem.rs`'s `Vec`s with a fixed
    array of blocks in a static, sized for the largest disk a carried
    test formats, and fixed-size arrays for its undo, dirty and kept
    state. Blocks that start as zeros are not stored in the `.dti`
    (the builder's call: the block device would test a different
    path).
  - **`bits` becomes a set of trits** (owner, 2026-12-20): 27 blocks to
    a word, `0` out and `+` in, union and intersection as `|` and `&`
    (`tmax`, `tmin`), with its summaries and count as before. It is an
    in-memory set, so the disk format does not change. This removes
    tryfs's only use of `B32`.
  - **The layout constants** (`BLOCK_WORDS`, the `E_` numbers and the
    rest of `include/layout.s` that the Rust crate's build script
    reads) come from a Tryst file the Makefile generates from
    `include/layout.s`, so the format keeps one source and the language
    needs no new feature (the builder's call).
  - A function that takes an `Option<&[Word]>` or uses a closure is
    rewritten in plain Tryst (two functions, a flag and a slice), with
    the reason in a comment.
  - `power.rs` and `check.rs`, and the tests that need them, come
    where they need no heap; the rest are listed for stage 3.
- The Makefile builds them with the pinned `detrytus tryst`, and the
  test run that CI already does runs their tests on the emulator.
- The tests carried are tryfs's: the modules' unit tests and the suites
  that go through `Fs` and the in-memory store (`data_tests`,
  `inline_tests`, `tests`, and the format, mount, supers and reserve
  tests where they need no heap). Stage 1's proofs in
  `rust/tryst/tests/trynum/` stay in detrytus as tests of the compiler.
- Each Tryst test carries the cases of a Rust test, value for value. A
  Rust test whose setup needs the heap (`Vec` of keys, `collect`) gets
  its data as static arrays. Where a Rust test cannot be carried
  without the heap or a closure, the Tryst side lists it as stage 3's,
  by name, so nothing is dropped silently.
- trylobite's `CONTEXT.md` and `docs/roadmap.md` (milestone 4, stage 2)
  record the tree and the rule that Rust copies stay until their last
  Rust user moves.

### Documents

`docs/tryst.md` grows with the stage (version 0.3): generics, traits,
the library, projections, tuples, atomics and the thread-safety rule,
and section 12 updated (`Drop` to stage 3). `docs/abi.md` changes only
if the memory map or a new layout needs it. CONTEXT entries record the
decisions in both repositories.

## Left to the builder

- Concrete syntax inside the constraints above (trait and `impl`
  syntax, how a `derive` is written, the ordering argument's spelling).
- How instantiated functions are named in assembly.
- The coherence rule's exact form, and how unused instantiations are
  pruned.
- The memory map's shape, as long as each ported test file runs as a
  single image with its in-memory disk.
- The fix for #164 (an explicit stack, a bigger thread stack, or both).
- Whether `fetch_add` wraps as the machine's atomics do or traps in
  test builds as `Word` does (#116 leaves it open): propose one in the
  plan, with the reason.
- Whether a lock on an `AtomicWord` needs a word futex operation in
  trylobite (#116): not needed for stage 2's proof, so record it, do
  not build it.
- How the work divides into pull requests, compiler first, the
  trylobite port last.
