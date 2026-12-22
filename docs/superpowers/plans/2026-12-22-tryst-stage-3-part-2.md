# Tryst stage 3, part 2: Drop, the heap, and formatted text

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tryst has destructors, a heap with `Box`, `Vec` and `String`, and `format` with the print forms; trylobite's `sort`, `grep` and `ls` are Tryst programs that pass the guest tests their Rust passes today.

**Architecture:** The move check already works out which values are moved where; it now also says what is dropped at each point, and lowering only writes that down, calling one generated drop function per type. The heap and its types are Tryst source beside the prelude, over five new `unsafe` builtins and one call the target supplies, `tryst_brk`. `v[i]` on a `Vec` is a place, as it is on an array, so the borrow rules need one addition and no new kind of borrow. `format` is a compiler builtin that becomes calls of `Show::show`. trystd in trylobite then gains buffered output, files that close themselves, `stat` and directory listing.

**Tech Stack:** Rust (workspace edition, no new dependencies), the crates `detrytus-tryst`, `detrytus-tc` (unchanged), `detrytus-asm`; Tryst source for the library; trylobite's Python tools and pytest guest tests.

**Spec:** `docs/superpowers/specs/2026-12-21-tryst-stage-3-design.md` (binding, with the amendment this plan's pull request makes to it), and `docs/tryst.md` 0.5.2 (binding for the language).

## For the owner to decide

Approving this plan accepts these. Each departs from the design or settles something it left open and visible to users.

1. **The allocator ships with the compiler, not with trystd.** The design has trystd supply `alloc` and `free` to the library as `extern fn`s. That cannot be built as written: a crate's functions carry its prefix and are code only where Tryst code calls them, so trystd has no way to define the symbol `alloc`. The fix chosen is smaller than an export attribute: one allocator, in Tryst, in the compiler's library, asking its target for one thing, more memory (`tryst_brk`). The bare machine and the guest then run the same allocator, and detrytus tests the one that ships. The cost: a change to the heap is a detrytus change and a new pin.
2. **`write(inout w, "..", args)` joins the four print forms.** It is what they become, and `ls` and `sort` need it to put many lines in one system call.
3. **Text sorts by code point, past ASCII too.** A two-tryte character starts with a negative tryte, so comparing trytes would put it before `A`. The library's text comparison orders by code point, which is also the order UTF-8 bytes give.
4. **Stage 3 ends without match guards, operator traits, `Send` and the `Sync` bound.** The design gives part 2 none of them and the three programs need none. Their refusals stop promising stage 3 and say "no stage planned". If they should have a stage, name it at approval.
5. **`parse_float` is not here.** Trython wants it; no program here reads a float, and reading one with correct rounding is work of its own. `Float` to text is here.

## Global Constraints

- The language is `docs/tryst.md` 0.5.2 plus sections 29 to 31, which Task 1 adds; where they disagree with this plan, `docs/tryst.md` wins. The tables below are what Task 1 writes.
- The compiler depends on `detrytus-tc` and `detrytus-asm` only.
- Errors are `file:line: message`, one per run, in plain words that name the fix; a refused program exits with `BAD_INPUT`; no input panics or overflows the compiler. A feature not built yet is refused through `error::not_yet`.
- **A program that uses none of this compiles to the same assembly, byte for byte.** `tryst_brk` and `tryst_write` are therefore written only into programs that reach them, on the bare machine and in the guest. The goldens do not change, and neither does the output for trylobite's `tryst/tryfs` and `tryst/fsd` at the pin.
- One concern per file. `check.rs` (1,769 lines), `parse.rs` (2,628) and `flow/lower.rs` (1,725) take calls into new files, not new bodies.
- Each new test is watched failing once. A test of dropping counts drops and checks their order; "it ran" is not a test of it.
- No binary in the language. Numbers print in decimal.
- `docs/abi.md` changes (drop functions, `tryst_brk`, `tryst_write`) are a version bump with a CONTEXT.md entry.
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` each run as their own command and are judged by exit status, never through a pipe. Emulator runs are bounded: `perl -e 'alarm N; exec @ARGV' -- detrytus run ...`.
- No em-dashes and no double hyphens in prose. Text in the repositories does not cite this plan's tasks. `docs/tryst.md` stays under 72 columns.
- trylobite: the Rust crates are unchanged; no existing guest test is edited to make a port pass; `detrytus.rev` moves in its own commit, after the detrytus pull request merges.
- Commits end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Agents never merge and never force-push.

## Language decisions (coordinator's calls, written into docs/tryst.md by Task 1)

### Dropping (section 29)

| Question | Decision |
|---|---|
| The trait | `trait Drop { fn drop(inout self); }` in the prelude. `impl Drop for T` stands in `T`'s module |
| What owns | A local, a `sink` parameter, an owned pattern or `for` binding, a closure's moved capture, and a temporary. A `let` or `inout` parameter, a projection, a `static` and what a raw pointer points at do not |
| When | At the end of the scope, on every way out of it: its end, `return`, `?`, `break`, `continue`. Never on a panic, which aborts |
| Order | Locals last declared first, then parameters last first. In a value: its own `drop`, then its fields, elements or live variant's payload in declaration order |
| Moved values | Not dropped. Moved on some paths: a drop flag, one per moved **part**, not per local. A value with a part moved out drops the parts that are left |
| Assignment | `x = e`, `s.f = e`, `v[i] = e`, `*p = e`: `e` is worked out, then the old value is dropped, then `e` is stored. No old value (not yet assigned, or moved), no drop |
| Temporaries | Dropped at the end of their statement, last made first. In the condition of an `if` or `while`, before the branch. In the subject of a `match`, `if let` or `while let`, after the arm. In a block's last expression, before the block's locals |
| A temporary left by an early exit | Dropped: in `f(make(), other()?)` the first argument is dropped when `?` returns, and so are the fields already built of a half-built literal |
| `let _ = e;` and `e;` | Drop the value at once |
| Dropping early | `drop(x)`, a prelude `fn drop[T](sink x: T) {}`. Every call that resolves to `Drop::drop` is refused, naming it: `x.drop()` and `Drop::drop(inout x)`. `Drop` is not a bound, so generic code cannot call it either |
| Assigning to a `static mut` | Drops the old value, as any assignment: a static always holds one. An `extern static` may not, so one of a type that needs dropping is refused |
| Refused | Moving a field out of a type that implements `Drop`; `Drop` on a `Copy` type, or deriving `Copy` or `Clone` on one; an `impl` for only some instances (`impl Drop for Vec[Word]`); a value that needs dropping as a `sink` argument of an `extern fn` |
| `Drop` on a borrow-holding type | Refused, for a type or an instance. Its `drop` would read the borrow at the end of the block, later than the last use the exclusivity check goes by |

### The heap types (section 30)

Five builtins, all `unsafe`, `T` taken from the pointer:

| Builtin | Does |
|---|---|
| `take(p: *const T) -> T` | moves the value out; the memory then holds none |
| `put(p: *mut T, sink v: T)` | stores without dropping what was there |
| `copy(to: *mut T, from: *const T, n: Word)` | moves `n` values, overlapping or not (`tmove`) |
| `size(p: *const T) -> Word` | the trytes from one `T` to the next, a constant |
| `slice(p: *const T, n: Word) -> [T]` | a view, only as the result of a `from` function |

`take`, `put` and `copy` are refused at a type that holds a borrow, when instances are collected and at the program's own call. This one rule covers `replace`, `swap`, `Option::take`, `Vec` and `Box`: each moves a value where the exclusivity check does not follow its borrows.

| Question | Decision |
|---|---|
| `v[i]`, `v[a..b]`, `v[..]` | On a `Vec` or `String`, a place rooted at the `Vec`, checked as an array's: `v[i].f = e`, `inout v[i]`, `match v[i]`. Compiler-known, for the library's two types only. `Index` stays refused for programs |
| `*b` | On a `Box`, its contents, with no `unsafe`: a place rooted at the `Box`, borrowed and checked as a field of it would be. Moving out of it is refused, naming `into_inner` |
| Slice methods and `for` | Through a view: `v[..].position(..)`, `for x in v[..]`. No conversion from `Vec` to `[T]` is made unasked; the error says to write `v[..]` |
| Borrows in a collection | `Vec` or `Box` of a borrow-holding type is refused, as section 26 says of collections |
| `String` | Its trytes are read only through `s[i]` and `s[a..b]`, so its text stays text. A cut inside a two-tryte character panics with `not a character boundary` |
| Comparing | Slices, `Vec` and `String` stay outside `==` and `<`: `same` and `compare_text` instead. A derived `Eq` or `Ord` on a struct with one is refused, naming the field. Without this a derive would compare addresses |
| Copying | `Vec::of(v[..])` and `String::of(s)`. Neither type is `Clone` |
| `Box::into_inner` | Takes the value and sets its own pointer to 0, which `Box`'s `drop` leaves alone |
| Out of memory | panics `out of memory`. A size past a word does too |

The API, and what of Trython's list each part answers:

```text
Vec[T]     new() of(s: [T]) (T: Copy)
           len(self) is_empty(self) last(self) -> Option[T] (T: Copy)
           push(inout self, sink x: T)          pop(inout self) -> Option[T]
           insert(inout self, i, sink x: T)     remove(inout self, i) -> T
           truncate(inout self, n)              append(inout self, s: [T]) (T: Copy)
           retain[F: FnMut(T) -> bool](inout self, inout f: F)
[T]        sort_by[F: FnMut(T, T) -> Trit](inout self, inout f: F)   stable
           swap(inout self, i, j)               reverse(inout self)
           same(self, other: [T]) -> bool (T: Eq)
String     new() of(s: [Tryte]) len(self) is_empty(self) clear(inout self)
           push(inout self, c: Word)            append(inout self, s: [Tryte])
           as_str(self) -> [Tryte] from self
Box[T]     new(sink x: T)                       into_inner(sink self) -> T
free       compare_text(a: [Tryte], b: [Tryte]) -> Trit   by code point
           parse_word(s: [Tryte]) -> Option[Word]
           replace[T](inout at: T, sink x: T) -> T    swap[T](inout a: T, inout b: T)
Option[T]  take(inout self) -> Option[T]
```

`from` is a keyword, hence `of`. The two functions on text are free
because a slice method cannot be for `[Tryte]` alone: slice methods are
found by name, whatever the element type.

| Trython's need | Answer |
|---|---|
| 1. `Vec` of owning elements, by projection, in a `match` | `v[i]` is a place |
| 2. Overwriting drops; taking one out | assignment, `replace`, `swap` |
| 3. `push`, `pop`, `insert`, `remove`, `truncate`, `reverse`, append | all present |
| 4. `String`: append, compare, view | `push`, `append`, `compare_text`, `as_str` |
| 5. Numbers to text and back | all but text to `Float` (decision 5 above) |
| 6. A sort whose comparison changes its captures | `FnMut` |
| 7. Files, arguments, exit status, `Result`s | trystd, Task 11. Reading by line is left to Trython: none of the three programs would use it |
| 8. Out of memory says so | the panic above |

### Text (section 31)

```text
trait Writer { fn write(inout self, s: [Tryte]); }
trait Show   { fn show[W: Writer](self, inout w: W); }
```

| Question | Decision |
|---|---|
| Errors | `write` gives none. A writer that can fail keeps its first error and gives it at its `flush`, so `Show` code has no `?` in it |
| Forms | `format(lit, ..) -> String`, `write(inout w, lit, ..)`, `print`, `println`, `eprint`, `eprintln`. A module's own item of one of these names hides it, as with any prelude name |
| The format | A string literal, checked at compile time. `{}`, `{:>N}` (spaces before), `{:0N}` (zeros after the sign), `{{`, `}}`. **These are all the specifiers**: `ls` uses `{:>3}`, `{:>4}`, `{:>8}` and `{:02}`; `sort` and `grep` use only `{}` |
| Widths | For `Tryte` and `Word` only, else refused. A longer number is written whole |
| Arguments | Worked out once each, left to right, before anything is written; each a `let` borrow |
| `Show` is on | `bool`, `Trit`, `Tryte` (a number), `Word`, `DWord`, `Float`, `[Tryte]` (text), `String` (text), `Box[T]` and `Vec[T]` (`[1, 2]`) where `T: Show`. A slice cannot implement a trait today, so the forms write a `[Tryte]` argument themselves |
| Printing | One `print` is gathered in a 243-tryte buffer in its frame and written when that fills and at its end. An error is dropped |

What a target supplies, as symbols, needed only by programs that use them:

| Symbol | Does |
|---|---|
| `tryst_brk(end: Word) -> Word` | makes memory reach `end` and gives where it now ends, or a negative number; 0 only asks |
| `tryst_write(stream: Word, p: *const Tryte, n: Word)` | writes all of it to stream 1 (output) or 2 (errors) |

## Who makes it, and who judges it

| Made | Judged | One definition |
|---|---|---|
| what is dropped at a scope's end | the lowering that writes it | `moves`' drop list; lowering decides nothing |
| "this type needs dropping" | the move check, lowering, `mono`'s call edges, the refusals | `types::needs_drop` |
| the drop function's symbol | its callers and `mono` | `mono::symbol` on a drop instance |
| a place through a `Vec` | the checker, flow, exclusivity, lowering | one test, by the prelude item and not the name `Vec` |
| the specifiers | the parser of formats, the lowering | the parsed `Piece`s |
| the size a block is freed with | the heap | the capacity `Vec` keeps, never its length |

## Review Focus

Each states the expected result and where it is tested. Those that say what happens today were run on today's compiler (main, 2026-12-22).

- **A type that reaches itself through a generic pointer overflows the compiler's stack today**: `struct Hold[T] { p: *mut T }`, `struct Tree { v: Word, l: Hold[Tree] }`. This is the shape of `Box`. Expected: compiles, prints a tree, drops each node once. (Task 1, Task 6)
- **A place whose address or view is kept while a later operand changes it is accepted today.** On arrays the later change is seen; on a `Vec` that grew, it is a read of freed memory. All of these run today: `see(a[i], change(inout a))` on a `Copy` struct, `a[0].see(change(inout a))`, a closure call and a tuple with the same shape, `a[0] == change(inout a)` on structs, `W { v: a[..], n: change(inout a) }`, `s.v[0][grow(inout s)]` and `s.v[0][..grow(inout s)]`. Expected: each refused, naming the place and the change. (Task 2)
- `v[i] = e` and `v[i] += e` work out `e` first and the place after, so an `e` that changes `v` is sound and stays accepted. Expected: a test pins that order. (Task 6)
- **A generic function that swaps two `inout` values moves borrows past the exclusivity check today**, and a view then outlives its array. Expected: unreachable from safe code, by the refusal of `take`, `put` and `copy` above; `docs/tryst.md` says that `unsafe` code copying a `T` through a pointer has the same duty. (Task 5, Task 7)
- **A `Copy` struct put in a literal is copied at once**, so `Q { p: a[0], n: change(inout a) }` is sound and stays accepted. (Task 2)
- **Moving or assigning a value while a view of it is used later is refused today.** Expected: still so for a `Vec`, for `drop(v)`, `v.push(..)`, and inside `match v[i]` and `for x in v[..]` (Task 6), and for `replace(inout v, ..)` (Task 7).
- **A trait method may itself be generic today**, which `Show` rests on. (Task 8)
- Drop flags: a value moved in one arm, in a loop that then breaks, before a `?`, and by part (`p.left` in one arm, `p.right` in the other). Expected: each part dropped exactly once on each path. (Task 4)
- A generic function at a `Copy` type and at one that needs dropping: no flag and no call in the first, one drop in the second. `MoveInfo` leaves generic bodies out today and records whole locals only. (Task 4)
- `x = f(x)`: no drop of the old `x`. `x = g(x[..])`: one, after `g`. (Task 4)
- `Some(_)` matched on an owned value: the payload is dropped, once, and the parts a pattern bound are not dropped again. (Task 4)
- A closure that moved an owned value in: called through `FnOnce`, passed on and called, never called. One drop each. (Task 4)
- Zero-size elements, `Vec[()]`: pushes, counts and drops with no division by zero and no allocation. (Task 6)
- Sort with a comparison that contradicts itself: some order, every element still there once. (Task 7)
- A `Vec` that grows at the top of the heap is not copied; one with a block after it is. (Task 5)
- A deep list of `Box`es drops by recursion and uses stack for each. Documented, and tested at 10,000 deep on the bare machine. (Task 6)

---

## Part 2a: detrytus (one branch, one PR; detrytus builds are free)

### Task 1: The document, and types that contain themselves

**Files:** Modify `docs/tryst.md` (0.6: sections 29 to 31; sections 8, 12, 14, 15, 17, 26 to match; the statement in section 7 of when a temporary ends), `docs/abi.md`, `rust/tryst/src/types.rs` (`holds_borrow`, layout, and any other walk of a type's fields), `rust/tryst/src/error.rs`, `rust/tryst/tests/missing.rs`; Test `rust/tryst/tests/recursive_types.rs`.

- [ ] **Step 1:** Write sections 29 to 31 from the tables above, each with a complete example program and the value its text works out.
- [ ] **Step 2: Failing tests:** `a_struct_reaches_itself_through_a_generic_pointer`, `an_enum_does`, `two_types_reach_each_other`, `a_type_that_grows_at_each_step_is_refused` (`struct S[T] { p: Hold[S[(T, T)]] }` used at `Word`, which hangs the compiler today; the direct `p: *mut S[(T, T)]` compiles today and still does), `a_struct_that_holds_itself_directly_is_refused`.
- [ ] **Step 3: Run** `cargo test -p detrytus-tryst --test recursive_types`: FAIL (the first with a stack overflow). **Step 4: Implement:** find which walk recurses first (a debugger's backtrace, not a guess), then give each such walk the set of instances it is inside; one met again adds nothing. A growing type never meets itself, so the walk also stops, with an error, at the two limits `mono` has: `DEPTH` (64) and `PARTS` (65,536 parts in one type), whichever comes first. The depth alone is not enough: this type doubles at each level. The test has a time limit. **Step 5: Run**: PASS.
- [ ] **Step 6: Commit** `docs: tryst.md 0.6, dropping, the heap and text` and `fix: tryst accepts a type that reaches itself through a pointer`.

### Task 2: A place stays borrowed until it is used

**Files:** Modify `rust/tryst/src/flow/lower.rs`, `rust/tryst/src/exclusive.rs`, `docs/tryst.md` (the exclusivity section); Test `rust/tryst/tests/borrows.rs`.

The rule: when an operand is a place whose address or view the code keeps while a later operand of the same expression runs, it is borrowed from then until the expression uses it. A scalar read into a register at once is not kept.

- [ ] **Step 1: Failing tests:** one for each shape in Review Focus, each expecting the refusal and the two names in it; and `a_scalar_operand_is_read_at_once` (`f(a[0], change(inout a))` on `Word`s stays accepted) and `a_struct_copied_into_a_literal_is_not_kept`.
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test borrows`: FAIL (the programs compile). **Step 3: Implement**, for every operand list at once: arguments, receivers, comparisons, literals, tuples, indexes and range bounds. What is kept is what lowering passes by address, or holds as a view; both ask one function, so that they cannot disagree. **Step 4: Run**: PASS.
- [ ] **Step 5:** Compile trylobite's Tryst trees. Report anything now refused, with the line; do not weaken the rule to pass it.
- [ ] **Step 6: Commit** `fix: tryst holds a place borrowed while later operands run`.

### Task 3: Drop functions, and values dropped whole

**Files:** Create `rust/tryst/src/lower/drop.rs` (a type's drop function; the calls), `rust/tryst/src/check/drop.rs` (the refusals); Modify `types.rs` (`needs_drop`), `prelude.tst` (`Drop`, `drop`), `check/item.rs`, `lower/mono.rs` (a drop instance, and the edges to it from code that drops), `emit.rs`; Test `rust/tryst/tests/drops_run.rs`, `rust/tryst/tests/drops_check.rs`.

**Interfaces:** `types::needs_drop(ty, ..) -> bool`; `Instance` for a type's drop function, taking the value's address in `a0`.

- [ ] **Step 1: Failing tests.** The run tests share one fixture, a `Noisy { id: Word }` whose `drop` appends its id to a `static mut` log that `main` reads, so each asserts the exact order: `a_local_is_dropped_at_the_end_of_its_scope`, `locals_drop_last_declared_first`, `fields_drop_after_their_struct_in_order`, `a_tuple_an_array_and_a_live_variant_drop_their_parts`, `return_break_and_continue_drop_what_they_leave`, `a_question_mark_drops_what_it_leaves`, `a_sink_parameter_drops_in_the_callee`, `a_panic_drops_nothing`, `a_static_is_never_dropped`. The check tests are one for each row of "Refused".
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement** for values never moved; a function that moves a value needing drop is refused as an internal limit until Task 4. **Step 4: Run**: PASS.
- [ ] **Step 5:** Compile every golden, and `tryst/tryfs` and `tryst/fsd` from trylobite's main, with the merge base's compiler and with this one: byte-identical. Keep the comparison as a script outside the repository and give its output in the task's report.
- [ ] **Step 6: Commit** `feat: tryst drops values that go out of scope`.

### Task 4: Moves, flags, assignment and temporaries

**Files:** Create `rust/tryst/src/moves/drops.rs` (what is dropped at each point; the flags); Modify `moves.rs`, `flow/lower.rs` (temporaries that own as locals of their statement; each point keyed by the syntax that leaves the scope), `lower/drop.rs`, `lower/matching.rs`, `lower/closure.rs`; Test `drops_run.rs`, `drops_check.rs`, `borrows.rs`.

**Interfaces:** `MoveInfo` becomes `drops: HashMap<DropPoint, Vec<DropAct>>` and `flags: Vec<(LocalId, Vec<Step>)>`. A `DropAct` names a place and is unconditional or behind a flag. Generic bodies are included; lowering skips an act whose type at the instance does not need dropping.

- [ ] **Step 1: Failing tests**, one for each line of the dropping table from "Moved values" to "`let _`", for a `static mut` too, and one for each of Review Focus's flag, generic, assignment, match and closure cases. Two more: `every_path_drops_each_value_once` (a generated family: move or not, in `if`, `match`, `loop`, before `?`, in the right side of `&&` and `||`, inside `debug_assert`; each program counts makes and drops and they are equal) and `a_loop_resets_its_flags`.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement.** Lowering reads the acts and works out none of its own. **Step 4: Run**: PASS, and Task 3's byte comparison again.
- [ ] **Step 5: Commit** `feat: tryst drops around moves, assignments and temporaries`.

### Task 5: The memory builtins and the heap

**Files:** Create `rust/tryst/src/check/memory.rs`, `rust/tryst/src/lower/memory.rs` (the five builtins), `rust/tryst/src/library/heap.tst`; Modify `lower/mono.rs` (sees the builtins; keeps the line of each call, so that a refused instance is reported at the nearest caller outside the library), `load.rs` (the library is several files, all the one module `prelude`, each error naming its own file), `resolve.rs` (`BUILTINS`, `START_SYMBOLS`), `emit.rs`; create `rust/tryst/src/start_heap.s` (`tryst_brk`: from the end of the program to the end of RAM) and `start_write.s` (`tryst_write`: the console, for both streams), each added after `start.s` only when reached; Test `rust/tryst/tests/memory.rs`, `rust/tryst/tests/heap.rs`.

**Interfaces (the library's own, not `pub`):** `heap_alloc(size) -> Word`, `heap_free(at, size)`, `heap_grow(at, old, new) -> Word`. Sizes in trytes; an address, or the panic.

- [ ] **Step 1: Failing tests:** each builtin on a `Word`, a `Tryte`, a struct and `()`; `each_needs_unsafe`; `slice_is_only_a_from_result`; `take_then_scope_end_drops_once`, `moving_a_borrow_through_a_pointer_is_refused`. The heap: `blocks_do_not_overlap` (10,000 allocations and frees from a fixed seed, each block filled and checked), `freed_neighbours_join`, `scattered_frees_are_merged_in_order`, `growing_at_the_top_does_not_move`, `growing_past_a_block_copies`, `shrinking_gives_the_tail_back`, `out_of_memory_panics`, `a_program_with_no_heap_has_no_heap_code`.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement** the heap as `crates/trystd/src/heap.rs` has it, with its two lists and its sort by address, on `Word` addresses, its lock an `AtomicWord` taken with `compare_exchange`. **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `feat: tryst has a heap`.

### Task 6: `Vec`, `Box`, and places through them

**Files:** Create `rust/tryst/src/library/vec.tst`, `library/boxed.tst`, `rust/tryst/src/check/heap_place.rs` (the one test for "a place through a library type"); Modify `check/place.rs`, `flow/lower.rs`, `exclusive.rs`, `lower/place.rs` (the header is read after the index is known), `error.rs`; Test `rust/tryst/tests/vec.rs`, `rust/tryst/tests/boxed.rs`, `borrows.rs`.

- [ ] **Step 1: Failing tests:** every method in the API at `Word`, at `Tryte` and at the `Noisy` type, with drops counted: `truncate`, `remove`, `retain` and overwriting each drop exactly what they should. Then `an_element_is_matched_and_changed_in_place`, `a_vec_of_vecs`, `every_kept_place_is_refused_on_a_vec_too`, `and_on_a_box` (`see(*b, change(inout b))`), `a_boxs_contents_do_not_move_out`, `a_value_that_changes_the_vec_is_stored_after`, `a_view_stops_push_move_and_drop`, `an_element_does_not_move_out`, `a_vec_of_a_borrow_is_refused`, `a_programs_own_vec_is_its_own`, `zero_size_elements`, `a_tree_of_boxes`, `ten_thousand_boxes_drop`, `for_over_a_vec_says_to_write_a_view`.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement.** **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `feat: Vec and Box`.

### Task 7: `String`, slices as text, and sorting

**Files:** Create `library/string.tst`, `library/sort.tst`; Modify `prelude.tst` (`replace`, `swap`, `Option::take`, the slice methods), `check/derive.rs` (the refusal naming the field); Test `rust/tryst/tests/string.rs`, `rust/tryst/tests/sort.rs`.

- [ ] **Step 1: Failing tests:** every method; `replace_swap_and_take_refuse_a_borrow_holder` (each at the line of the program's own call); `compare_text_orders_by_code_point` (all pairs of: empty, `a`, `ab`, `é`, U+2672 (9,842, the first that takes two trytes), U+1D11E, U+10FFFF, against their code points); `a_cut_inside_a_character_panics`; `parse_word_takes_the_range_and_no_more` (both ends, one past each, empty, `-`, `+5`, a space). `sort_by`: against Rust's `sort_by` on 200 seeded inputs of length 0 to 200 with many equal keys, checking stability; `Noisy` elements all survive; `a_comparison_changes_its_captures`; `a_comparison_that_contradicts_itself_loses_nothing`.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement.** The sort is `bin/sort`'s bottom-up merge through one scratch block. **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `feat: String, and sorting`.

### Task 8: `Show` and the format forms

**Files:** Create `library/show.tst`, `library/float_text.tst` (from `rust/tryst/tests/trynum/decimal.tst`, whose test then uses the library's), `rust/tryst/src/check/format.rs` (the format string to `Piece`s; the arguments), `rust/tryst/src/lower/format.rs`; Modify `resolve.rs`, `flow/lower.rs`; Test `rust/tryst/tests/format.rs`.

- [ ] **Step 1: Failing tests:** each type's text, with both ends of `Tryte`, `Word` and `DWord`, 0 and -1; floats against `tests/trynum/floats.txt`; widths shorter than, equal to and longer than the number, `{:02}` of -5 and of 7. Refusals, each naming its place in the format: too few arguments, too many, `{:<4}`, `{x}`, a lone `{`, a lone `}`, a width on text, a format that is not a literal, a type without `Show`. Then `arguments_run_once_in_order_before_any_output`, `a_users_show_nests`, `one_print_is_one_write` (a counting `tryst_write`), `a_long_print_is_written_whole`, `a_temporary_argument_drops_after_the_call`, `a_modules_own_print_hides_the_form`.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement.** **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `feat: Show, format and the print forms`.

### Task 9: The whole, and the detrytus PR

**Files:** Modify `rust/tryst/tests/doc_examples.rs` (sections 29 to 31), `rust/tryst/tests/missing.rs`, `docs/tryst.md` section 12, `CONTEXT.md` (what was decided while building), `README.md` where it says what Tryst has.

- [ ] **Step 1:** One program that uses all of it, compiled and run: read numbers from text, keep them in a `Vec` of structs that own `String`s, sort, `retain`, print a table; with every allocation freed at the end (the heap is one block again).
- [ ] **Step 2:** Rebuild trylobite's tryfs, fsd and Tryst programs with this compiler: byte-identical to the pin's.
- [ ] **Step 3:** `cargo test`, clippy and fmt, each its own command. A fresh reviewer reads the whole diff for faults between the tasks, first of all drops on early exits and views into a `Vec`; each finding comes with a test that fails before its fix.
- [ ] **Step 4:** Open the PR, "Tryst stage 3, part 2: Drop, the heap and text", and stop for the owner's merge.

## Part 2b: trylobite (a fresh branch off main, after the detrytus PR merges)

### Task 10: The pin, the glue and the baseline

**Files:** Modify `detrytus.rev` (its own commit), `tools/fs.py` (`tryst_host` adds each new file only when the program calls it; `lib/tryst-sys.s` goes into every program); Create `lib/tryst-brk.s` (`tryst_brk` over `SYS_BRK`), `lib/tryst-write.s` (`tryst_write` over `SYS_WRITE`, made again after `E_INTR`); Test `tests/tstheap.tst`, `tests/test_tryst_programs.py`.

- [ ] **Step 1:** Record the Rust `sort`, `grep` and `ls` before anything changes: image size in trytes, and steps on one hart at a fixed seed, for `sort`, `sort -n` and `sort -u` of `tools/benchmark.py`'s 10,000 lines, `grep` over the same, and `ls -l bin`.
- [ ] **Step 2: Failing tests:** `test_a_tryst_program_grows_its_heap_and_frees_it`, `test_out_of_memory_is_said_and_ends_the_program` (standard error and `RUST_PANIC`), `test_a_program_without_a_heap_is_no_larger` (the programs already ported, against their sizes before the pin moved).
- [ ] **Step 3: Run** `uv run pytest tests/test_tryst_programs.py`: FAIL. **Step 4: Implement.** **Step 5: Run**: PASS.
- [ ] **Step 6: Commit** `build: give Tryst programs a heap`.

### Task 11: trystd's core

**Files:** Modify `tryst/trystd/{lib,env,io,fs,error,os}.tst`, and the ported programs' `main.tst` where a signature changes; Create `tryst/trystd/time.tst` (`Utc` from seconds: year to minute); Test `tests/tststd.tst`, `tests/test_tryst_programs.py`.

**Interfaces:**

```text
env::Args   at(self, i) -> [Tryte] from self          text, no longer an address
env::Vars   vars() -> Vars; at(self, i) -> [Tryte] from self    "NAME=value"
            count; find(self, name: [Tryte]) -> Option[Word]    its index
env::number(s: [Tryte], base, most) -> Option[Word]
io::Out     implements Writer; to(fd) -> Out; flush(inout self) -> Result[(), Word]
io::read(fd, inout buf) -> Result[Word, Word]         read_to_end(fd, inout v: Vec[Tryte])
fs::File    closes when dropped; open(path), create(path) -> Result[File, Word]; fd(self)
fs::stat(path) -> Result[Stat, Word]                  type, links, size, mode, uid, gid, mtime
fs::Dir     open(path); next(inout self, inout name: String) -> Result[bool, Word]
```

- [ ] **Step 1: Failing tests:** each of the above from a guest test program; `a_file_is_closed_when_dropped` (more opens than `NDESC` in a loop); `a_path_with_a_0_in_it_is_refused`; `utc_agrees_with_python` (a table: 1969, 1970, 2000-02-29, 2100-03-01, now); the existing long-path and error-text tests unchanged.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement.** A path is copied with its 0 into a `PATH_MAX + 1` buffer; a longer one is `E_NAMETOOLONG`. `env::tryte`, `length`, `is`, `first_var`, `next_var` and `var` go, and `printenv`, `head`, `uname` and `chmod` move to the calls above: they read any address from safe code. `error.tst` keeps its `o.str(..)` arms, which a test compares with the Rust's words, so `io::Out` keeps `str`. `Out::arg`, which takes an address, goes: its callers have text now, and `os::release` gets the kernel's as a view of the buffer it read. Two edges change panics if ported carelessly and get tests: `head ''` (an empty argument has no first tryte) and an environment entry with no `=` (its value is empty). A new guest test program is one file: the build does not notice a change in a module of one. **Step 4: Run** the tests of every program already ported: PASS, with their sizes reported.
- [ ] **Step 5: Commit** `tryst: trystd's text, files and output on the heap types`.

### Task 12: `grep`

**Files:** Create `bin/grep/main.tst`; Modify `tests/test_tryst_programs.py` (`PORTED`), Test the three `test_grep_*` of `tests/test_file_tools.py`, `tests/test_login.py`.

- [ ] **Step 1: New tests,** run on the Rust `grep` first and kept only where it passes, or marked as a difference: a line of exactly 728, 729 and 730 trytes; no newline at the end; an empty TEXT; `-v`; output that fails (exit 2); `two_files_one_missing` with the complaint in its place among the lines. For Tryst alone: `a_character_is_not_found_inside_another` (the second tryte of U+1D11E is `φ`: `grep φ` does not match it).
- [ ] **Step 2: Port,** with the stack buffers kept: it uses no heap and stays within its one page. It flushes before each read and before each complaint, so a line typed at the console is answered at once and output keeps its order.
- [ ] **Step 3: Run** those tests: PASS. **Step 4: Commit** `grep: in Tryst`.

### Task 13: `sort`

**Files:** Create `bin/sort/main.tst`; Test the four `test_sort_*` of `tests/test_text_tools.py`, and new ones in `tests/test_tryst_programs.py`.

- [ ] **Step 1: New tests,** on the Rust first as above: `-n` with signs, fractions, leading zeros and `-0`; `-b`; `-k2` past the last field; `-k 2,1`; `-u` keeping the first; stability under `-k`; `-o` onto an input; an unreadable second file leaving `-o`'s file alone; an empty input; 10,000 lines against Python. For Tryst alone: characters past ASCII in code-point order.
- [ ] **Step 2: Port.** `-f` compares by code point after turning `a` to `z` into capitals, as the Rust does; it has a test past ASCII. An element read more than once in a loop is read into a local first: in `upper` that was the difference between slower and faster than the Rust. Lines are `(start, end)` pairs in a `Vec`, sorted with `sort_by`; `-u` is `retain` with the last kept line captured; the text is compared with `compare_text`; output through one `Out`, flushed at the end.
- [ ] **Step 3: Run**: PASS. **Step 4: Commit** `sort: in Tryst`.

### Task 14: `ls`

**Files:** Create `bin/ls/main.tst`; Modify `tools/fsbench.py` (it names `bin/ls/main.rs`; take the file from `fs.program_sources`); Test every file that runs `ls`: `tests/test_{devices,file_tools,fs,fsck,fsd_slots,init,login,permissions,setgid_webroot,shell,ssh,shell_editing,shell_files,shell_pipes,shell_redirect,shi_not_mul}.py`, `tests/test_fsbench.py`.

- [ ] **Step 1: New tests,** on the Rust first: `-la` together; two paths with headings, one missing between them; a file as PATH; `-` as PATH; every mode of setuid, setgid and sticky with and without its `x` (16 combinations, against Python's `stat.filemode`); a size past eight columns; a directory given with its slash.
- [ ] **Step 2: Port.** The mode's bits are read by arithmetic, as `tryst/fsd` does. Columns are `write(inout out, "{:>3} {:>4} {:>4}{:>8} ", ..)`. It flushes before each complaint.
- [ ] **Step 3: Run**: PASS. **Step 4: Commit** `ls: in Tryst`.

### Task 15: Measure, document, and the trylobite PR

**Files:** Modify `CONTEXT.md` (an entry: the heap's home, text order, what changed shape, the figures), `docs/roadmap.md`, `docs/filesystem.md` where it describes `ls`, `AGENTS.md`, `README.md`, `tryst/tryfs/STAGE3.md` (the larger disk now has a heap to stand on: carry its test, or say what still stops it).

- [ ] **Step 1:** Task 10's measurements again. Each program's size and steps beside the Rust's go in the PR; anything slower or larger is said first, with its cause. `tests/test_program_pages.py` records one page past its own for `sort` and for `ls`, none for `grep`: fewer is recorded there, and more is the owner's to accept before it is.
- [ ] **Step 2:** `make`, `make tryst-test`, the full pytest suite, CI's two `ruff` commands, each its own command; long suites side by side where they share nothing.
- [ ] **Step 3:** A fresh reviewer reads the whole diff; findings as in Task 9.
- [ ] **Step 4:** Open the PR, "sort, grep and ls in Tryst". Its body asks the owner whether the unbuilt `main.rs` of every ported program goes now; `tests/test_path_independent_builds.py` reads `hello`'s and `tests/test_rust_work.py` builds `echo`'s, so both change with them. Stop for the owner's merge.
