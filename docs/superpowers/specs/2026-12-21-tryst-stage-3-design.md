# Tryst stage 3: closures, iterators, the heap, and the first server

Status: design agreed with the owner, 2026-12-21. Input to two plans.
Builds on the language design
(`2026-12-13-native-language-design.md`, "Staging", stage 3), the
stage 2 design (`2026-12-20-tryst-stage-2-design.md`), `docs/tryst.md`
0.4, and trylobite's roadmap, milestone 4 (trylobite#214).

## Intent

Stage 2 gave Tryst generics, traits, `Option`, `Result` and atomics, and
proved them by porting tryfs into trylobite. Stage 3 adds what programs
and servers lean on: closures, iterators, destructors, a heap with
`Vec`, `String` and `Box`, and formatted output. It moves the first
running code: a server and three programs that the guest runs in place
of their Rust.

Why: the roadmap names stage 3 next (trylobite#214), and the owner put
trylobite's Rust work on hold so that Tryst can take over. Each Tryst
stage is proven by moving real code, so stage 3 is done when real
trylobite code runs as Tryst.

What success looks like:

- **Part 1:** fsd, trylobite's file server, is Tryst. It runs on the
  Tryst tryfs from stage 2, the guest boots with it, and trylobite's
  file tests pass with it in place of the Rust fsd.
- **Part 2:** trystd's core is Tryst, with a heap, and `sort`, `grep`
  and `ls` are Tryst programs built on it, passing the tests that cover
  them today.

## The two parts (owner's decision)

Stage 3 runs in two parts, each with its own plan, and each ending in a
detrytus PR (the compiler) and then a trylobite PR (the port against
the new pin), as stage 2 did. Part 1 lands before part 2 starts. One
design covers both because their decisions are shared: closures shape
the heap types' APIs, and `Show` leans on traits and closures. A lesson
from part 1 that changes part 2 amends this document.

The owner chose this over fsd alone (the heap would stay unproven: fsd
is `no_std` and has no `Vec`, `String`, `Box` or `Drop`) and over
trystd and programs alone (fsd would wait). See Approaches.

### Part 1: closures, iterators, fsd

- **Closures** (owner's decision on syntax): `fn(x) x + 1`, and
  `fn(x) { .. }` for a body. `fn` is the keyword that already names a
  function; `|` keeps its one meaning, tritwise union. Parameter types
  may be written (`fn(x: Word) ..`) and are otherwise inferred from the
  bound the closure is passed to.
- **Capture** (the language design's rule): a closure that does not
  escape its call may capture borrows; one that is stored or returned
  captures by move only. The checker decides which by where the closure
  goes, with the block-local rule for borrow-holding values.
- **Taking a closure:** compiler-known traits `Fn`, `FnMut` and
  `FnOnce`, written `F: Fn(Word) -> bool`, as `Copy` and `Eq` are known
  today. Closures are monomorphised like any generic argument: no
  closure is boxed and there is no `dyn`.
- **Named functions as closures** (coordinator's call): a function item
  is accepted wherever an `F: Fn(..)` is. A function pointer type
  (`fn(Word) -> Word` as a type) stays refused, as today: nothing in the
  proof needs one, and the trait covers every use the port has.
- **Walking a collection: borrows are passed down, never handed back**
  (owner's decision, after the builder check). Tryst has no reference
  type for one element (a slice is its only borrow), and it gets none:
  - `for d in v` over a slice binds each element as a `let` borrow, and
    `for inout d in v` as an `inout` one. These are built into the
    language; no iterator object is made.
  - Slice methods that look at elements take a closure whose parameter
    is a borrow of each element: `any`, `all`, `position`, `find` (its
    index), `count`, `for_each`, and in part 2 `sort_by` and `retain`.
    fsd's `self.devs.iter().position(|d| ..)` becomes
    `self.devs.position(fn(d) ..)`.
  - The `Iterator` trait (`type Item; fn next(inout self) ->
    Option[Self::Item];`, in the prelude) yields owned values: ranges,
    the elements of a slice of a `Copy` type, indices, a string's
    characters. `for x in e` works over any iterator (today `for` takes
    only a `Word` range).
  - A struct holding a slice (such as the iterator over a `Copy` slice)
    is **borrow-holding by inference**, with no new syntax, as `Sync` is
    inferred: it may live in a local until the end of its block, never
    in a field of a type that is not itself borrow-holding, a
    collection, an escaping closure or a return other than a `from`
    projection. A borrow-holding type may be a type argument, and the
    instance is borrow-holding. A closure that captures a borrow is
    borrow-holding the same way.
  - The adapters are the ones the proof uses (`map`, `filter`,
    `enumerate`, `sum`, `count` on iterators; `map`, `and_then`,
    `is_none_or`, `map_err` and the like on `Option` and `Result`), not
    Rust's whole library; others come as later code needs them. They are
    written in Tryst in the prelude.
- **Crates** (coordinator's call; "settled when a second crate moves",
  and fsd is that crate): a crate is named to the compiler
  (`--crate tryfs=tryst/tryfs/lib.tst`) and used by its name
  (`use tryfs::fs::Fs`); its paths start at its own root, as they do
  today, and its symbols are prefixed with its name, so one image's
  symbol table holds several crates. `pub` is the boundary, as between
  modules. The "another crate" refusal goes.
- **A process target** (coordinator's call: plumbing, not language):
  `detrytus tryst` can build a trylobite process and a server section,
  not only a bare-machine image. Its glue is new and Tryst-shaped, in
  trylobite's `lib/` (`tryst-start.s`, `tryst-sys.s`): values pass as
  words, the arguments as Tryst strings, errors as negative words. The
  Rust glue is not reused: it lays out arguments as bytes and masks
  results to 32 bits, which would bring binary back into trystd. The
  register-passing fast paths the Rust glue has for pipe reads and
  writes are kept. fsd stays a section of the boot image (its `fs$`
  names, its stack budget against `FS_STACK_PAGES`), built the way
  tools/server.py builds the Rust one.
- **fsd's mode bits** (coordinator's call): the Rust fsd tests
  permission bits through `B32`. The Tryst fsd reads bit k as
  `mode / 2^k % 2` (a helper), so no binary type comes in. The
  permission numbers on the disk are unchanged: the kernel and every
  program read them, and changing that format is out of scope.
- **The port:** `tryst/fsd/` in trylobite (beside `tryst/tryfs/`),
  using the Tryst tryfs. fsd's block windows (`win.rs`) implement
  tryfs's `Store` trait, as in Rust. The Rust fsd stays in the tree.
  The build switches the guest to the Tryst fsd once it passes, and the
  Rust fsd is removed in a later change once nothing needs it (the
  owner's call at that PR).

### Part 2: `Drop`, the heap, collections, formatting, programs

- **`Drop`** (the language design's decision): a type may implement
  `Drop`; its `drop` runs when its owner goes out of scope, with drop
  flags for conditional moves. Panics abort, so there is no unwinding
  and no drop order on panic.
- **The heap:** trystd's allocator in Tryst, getting pages from the
  kernel's `brk` as the Rust one does, with the same free-list design
  (crates/trystd/src/heap.rs), unless the builder finds a simpler one
  that the programs' benchmark does not mind. Its lock stays
  (stage 2's `AtomicWord`), so a later threaded program needs no
  change.
- **Where the library types live** (coordinator's call, after the
  builder check): `Box`, `Vec`, `String`, `Show` and the writer trait
  are in a library shipped with the compiler (beside the prelude), over
  an allocator interface: `alloc` and `free` as `extern fn`s. trystd's
  heap supplies them in the guest; a small allocator in the
  bare-machine start code supplies them for detrytus's own tests. So
  `format` and the print forms name types the compiler knows, and
  detrytus tests `Drop`, `Vec` and `format` without trylobite. The
  print forms write to a writer the target supplies (trystd's console
  in the guest, the console device on the bare machine).
  *Amended 2026-12-22, by part 2's plan:* the allocator itself is in
  that library, not in trystd, and the one thing a target supplies for
  it is `tryst_brk`, which makes memory reach an address. A crate cannot
  define a symbol for an `extern fn` to name (its functions carry its
  prefix, and are code only where Tryst code calls them), so trystd
  could not supply `alloc`. One allocator then serves both targets, and
  detrytus tests the one the guest runs. For the print forms a target
  supplies `tryst_write`.
- **`Box`, `Vec`, `String`:** built on the allocator and `Drop`, with
  projections for element access (`v[i]`, `v[a..b]`, `s.as_str()`),
  never a stored reference. `String` uses the variable-tryte encoding
  settled in stage 1 (a code point in one tryte, 0 to 9,841, or two).
  How indexing and slicing work on `Vec` and `String` (operator syntax
  on a library type, or methods) is the builder's, decided against stage
  2's "no operator traits" rule: a narrow, compiler-known `Index` for
  projections is acceptable if the builder judges it the smaller change,
  and is recorded as a decision.
- **Formatting** (owner's decision, the long-lived option): a `Show`
  trait (`fn show(self, inout w: W)` for a writer `W`) and a writer
  trait underneath, implemented for the primitives, strings and the
  library types; and on top, `format("x = {}", x)` and the print forms
  (`print`, `println`, `eprint`, `eprintln`, writing to a writer),
  built into the compiler: the format string is checked at compile time
  against its arguments and lowered to `Show` calls. Not user macros:
  Rust's `format_args!` is a compiler builtin too, so a later macro
  system would leave this as it is. Format specifiers are the ones the
  three programs use (width, fill, alignment and the like), named in
  the plan.
- **trystd's core in Tryst:** the heap (the allocator above), the
  console and file I/O, arguments and environment, process exit, as far
  as the three programs need. Threads, locks with guards, networking,
  signals and users stay in Rust until a program needs them (the
  `MutexGuard` storing a reference is a design question of its own).
- **The programs:** `sort`, `grep` and `ls` (bin/sort, bin/grep,
  bin/ls, about 600 lines of Rust): a program whose directory holds a
  `main.tst` is built by `detrytus tryst`, as `main.rs` and `main.tc`
  are by their tools. Each replaces its Rust in the guest once it passes
  the tests that cover it.

## Goals

- Closures, `Fn`/`FnMut`/`FnOnce`, iterators and `for` over them.
- A process target for `detrytus tryst`.
- fsd in Tryst, running in the guest, passing trylobite's file tests.
- `Drop`, a heap, `Box`, `Vec`, `String`.
- `Show`, a writer, `format` and the print forms, checked at compile
  time.
- trystd's core in Tryst; `sort`, `grep` and `ls` in Tryst, passing
  their tests.

## Non-goals

- No `dyn`, no function pointer types, no user macros, no operator
  traits beyond what the plan records for indexing.
- No threads, locks with guards, networking, signals or users in
  Tryst's trystd.
- No change to trylobite's formats: the disk, the protocol, mode bits,
  the process ABI.
- No other programs or servers move. ipd, the other programs and the
  kernel stay as they are (the kernel is stage 4).
- The Rust copies are not removed in this stage's PRs, except where the
  owner says so at review.

## Anti-goals

- A port that passes because its tests were weakened. Tests are carried
  value for value (stage 2's rule), and the guest's own tests are the
  proof for fsd and the programs.
- Binary coming back in: no binary integer type, no binary operators,
  no `usize`. Binary stays at outside formats, as builtins in a library.
- A stored reference by another name: a closure, an iterator or a
  collection holding a borrow past its block.
- A slower guest without saying so. fsd and the programs are measured
  against their Rust (the existing benchmarks and step counts), and a
  regression is reported in the PR with its cause, not hidden.

## Constraints

- detrytus: `cargo test`, `cargo clippy --all-targets -- -D warnings`,
  `cargo fmt --check` pass after every task, each as its own command;
  every run bounded in wall time.
- trylobite: its Rust crates do not change; each port lands after its
  detrytus PR is merged and `detrytus.rev` moves to it.
- Errors stay `file:line: message`; what stage 3 does not have is
  refused by name in the not_yet form.
- ABI `docs/abi.md` 0.3; a closure's layout and calling convention, and
  the process target, go into it with a version bump if they change
  anything it states.
- Prose: no em-dashes or double hyphens. Agents never merge or
  force-push.

## Approaches

How the language is built was settled by the language design (a front
end on Trice's back end). The choices here were about scope and order:

1. **One design, two parts, each with its own plan and PR pair**
   (chosen). fsd lands early; four PRs of stage 2's size.
2. One plan for the whole stage: fsd waits for the heap; one large PR
   pair.
3. Two designs, one per part: part 2 designed with part 1's lessons, but
   shared decisions split across documents.

On the proof: fsd alone (the heap unproven), trystd and programs alone
(fsd waits), or both in two parts (chosen). On trystd's extent: its
core plus three programs (chosen), all of trystd (threads and locks,
close to stage 4), or every program that needs only the core (several
times stage 2's size).

On formatting: writer methods only (quick, wordier), a compile-time
`format` (long-lived, on top of `Show`), or user macros (a separate
decision). The owner chose `Show` and a writer with the compile-time
`format` on top.

On closure syntax: `fn(x) x + 1` (chosen), Rust's `|x| x + 1` (`|`
would mean two things), or `x => x + 1` (`=>` already ends a match
pattern).

On walking a collection of non-`Copy` elements: borrows passed down,
through `for` bindings and closure parameters, with `Iterator` yielding
owned values (chosen); or a one-element borrow type (`Ref[T]`) that
`next` can return, porting Rust's chains almost as they are but adding
a reference type in all but name, which the language design avoided.

## Left to the builder

- The plans: task order, files, tests, within the part split above.
- Closure layout (an anonymous struct of its captures, by value or by
  borrow) and how `Fn` calls lower, within the ABI.
- How the process target is selected and packaged in trylobite's build.
- Indexing on `Vec` and `String` (see Part 2), recorded as a decision.
- The heap's algorithm, if simpler than the Rust's and no slower on the
  benchmark.
- The format specifiers, from what the three programs use.
- Which guest tests prove fsd and each program, named in the plans.
