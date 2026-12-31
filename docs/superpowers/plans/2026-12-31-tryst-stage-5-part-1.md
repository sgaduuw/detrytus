# Tryst stage 5, part 1: the ground

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tryst has match guards and `let .. else`, a heap that does not slow down as a program grows, an ordered map, and the text functions the assembler starts with.

**Architecture:** A guard and an `else` block are each held as an expression, in `Arm` and in `Stmt::LetPat`, so the walks reach them as they do any other. A guarded `match` tries its arms in order. A guard sees names of its own, read-only views of the same parts; to the checks, the arm's names are bound, and moves made, only after it holds. The code puts the parts in place before it, where the guard reads them. The heap gets a list for each small size in front of today's list, which is kept for the rest. The map is a sorted `Vec` of keys beside a `Vec` of values, written in Tryst.

**Tech Stack:** Rust (workspace edition, no new dependencies) in `detrytus-tryst`; Tryst in `rust/tryst/src/library`.

**Spec:** `docs/superpowers/specs/2026-12-31-tryst-stage-5-design.md` (binding, with the amendment this plan's pull request makes to it), and `docs/tryst.md` 0.7 (binding for the language).

## For the owner to decide

Approving this plan accepts these. Each settles something the design left open.

1. **Small means a block of up to 486 trytes, cut from pieces of 4,374.** The compiler's own allocations, replayed through this design (MEASURED; each growth counted as a new block, and memory never refused), against the figures in the design, which had size lists for large blocks too:

   | Input | Heap, M trytes | In the design | Free blocks visited per allocation |
   |---|---:|---:|---:|
   | the kernel | 10 | 11 | 0.9 |
   | fsd | 20 | 23 | 3.7 |
   | tryfs with its tests | 44 | 52 | 2.6 |

   Today's heap visits over 1,500. A freed small block serves only its own size, until memory runs out: then all of them are joined and the request is tried again, so a program fails for want of memory no sooner than its free memory is really too scattered.
2. **The map is a sorted `Vec`**, named `OrdMap`, since the prelude has an iterator called `Map`. 30,000 scattered keys put in and looked up again took 23 M steps and 2.2 s on the emulator, nearly all of the time for moving keys, which steps do not count; in rising order they took 0.2 s (MEASURED, on a trial version). If a use turns up where that shows, a tree can go behind the same functions, but not behind `keys`, `values` and `values_mut`, which give slices. A set is `OrdMap[K, ()]`, which needs no second type: this departs from the design's "map and set".
3. **A guard only looks.** In `P if c => ..` the names of `P` cannot be changed or moved in `c`, as in Rust. Where `P` is `A | B` and both match a value, `c` is tried once, with the first that matches; Rust tries it with each. No arm in the code to port depends on that (TRACED).
4. **A `match` with a guard tries its arms in order**, so it never becomes a `br3` or a table.
5. **`let P = e;` takes a struct pattern too**, `let Point { x, y } = p;`, where today it takes only a tuple. It comes with `let .. else`, which needs the same reading of a pattern.
6. **Four text functions, not a list of guesses:** `starts_with`, `ends_with`, `find` and `trim`, on text only: plain functions that never match inside a character. The assembler's plan adds what it turns out to use.

## Global Constraints

- Where `docs/tryst.md` and this plan disagree, `docs/tryst.md` wins once Task 1 has changed it.
- The compiler depends on `detrytus-tc` and `detrytus-asm` only.
- Errors are `file:line: message`, one per run, in plain words that name the fix. No input panics the compiler.
- **A program that uses none of this compiles to the same assembly, byte for byte**, comments that give a line of the library aside, if it has no heap. One with a heap changes in the heap's functions and wherever they are copied into a caller. `detrytus tc` and `detrytus ll` give the same output for every input.
- One concern per file. The map and its key trait go in one new file, `library/map.tst`; the text functions beside `compare_text` in `string.tst`; `let .. else` in `check/try_let.rs`.
- Each new test is watched failing once.
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` each run as their own command and are judged by exit status, never through a pipe. Emulator runs are bounded: `perl -e 'alarm N; exec @ARGV' -- detrytus run ...`.
- No em-dashes and no double hyphens in prose. Text in the repository does not cite this plan's tasks. `docs/tryst.md` stays under 72 columns.
- Commits end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Agents never merge and never force-push.

## Language decisions (written into `docs/tryst.md` by Task 1)

| Question | Decision |
|---|---|
| `P if c => e` | `c` is a `bool`, tried when `P` matches. If it is false, the next arm is tried |
| `if let` as a guard | Refused, saying to match inside the arm |
| The names of `P` in `c` | Read-only views, whatever is matched, and copies of `Copy` parts. Changing one, moving one, or passing one `inout` or `sink` is refused, saying it can be done in the arm |
| What is matched, during `c` | Borrowed, read-only: `c` cannot change or move it. `c` may change other things, and that stays when it is false |
| When parts are moved | After `c` holds. When it is false nothing has moved, and the value is whole for the next arm |
| Whether all is covered | An arm with a guard covers nothing. `x if true` is not looked into |
| An arm after ones that cover it | Is a warning, with a guard or not |
| `let P = e else { .. };` | The names of `P` are in scope after it, in the same block, and hold what a `let` pattern's do today. They are not in scope in the `else` block |
| The `else` block | Must not reach its end: its type is `!`. Otherwise an error, naming `return`, `break`, `continue` and `panic` |
| When the pattern does not match | `e`'s temporaries, and its value if it is one, are dropped before the `else` block runs |
| `e` ends in `}` before `else` | Refused, saying to put it in parentheses, as in Rust |
| `P` always matches, with an `else` | A warning, as for `if let` |
| A lone name after `let` | With no `else`, a new local, as today. With one, the name of a unit variant or a constant is that value, as in a `match`; any other, and `_`, is an error: there is nothing to fail |
| `P` can fail, with no `else` | Today's error, which now names `else` first |
| `let mut x = e else ..`, and `mut` inside a pattern | Refused, saying to bind it and then write `let mut y = x;` |

## The library (written into `docs/tryst.md` by the task that adds it)

| `OrdMap[K, V]`, `K: Key` | Does |
|---|---|
| `OrdMap::new()`, `len(self)`, `is_empty(self)` | as for a `Vec` |
| `find(self, k: K) -> Option[Word]` | the index of `k` |
| `find_text(self, k: [Tryte]) -> Option[Word]` | the same on `OrdMap[String, V]`, with no `String` made |
| `search(self, f) -> Result[Word, Word]` | the index of the key for which `f(key)` is zero, or where it would go; what both use |
| `insert(inout self, sink k: K, sink v: V) -> Option[V]` | puts `v` at `k`, gives what was there |
| `slot(inout self, sink k: K, sink v: V) -> Word` | the index of `k`, put in with `v` if it was not there |
| `remove(inout self, k: K) -> Option[V]` | takes it out |
| `keys(self)`, `values(self)`, `values_mut(inout self)` | views, in the order of the keys; an index above is one into both. To change a value: `let v = m.values_mut(); v[i].push(4);` |

`Key` is `trait Key { fn order(self, other: Self) -> Trit; }`, implemented for `Word`, `Tryte`, `String` and a pair of keys. A program implements it for its own types. The keys cannot be changed in place.

| Text | Does |
|---|---|
| `starts_with(s: [Tryte], p: [Tryte]) -> bool`, `ends_with` | whether `s` begins or ends with `p` |
| `find(s: [Tryte], p: [Tryte]) -> Option[Word]` | where `p` first is, never inside a character; 0 for an empty one |
| `trim(s: [Tryte]) -> [Tryte] from s` | without the spaces, tabs, newlines and carriage returns (13: there is no `'\r'`) at its ends |

## Who makes it, and who judges it

| Made | Judged | One definition |
|---|---|---|
| "this block is small" | `heap_new`, `heap_give`, `heap_grow` | one function from a size to its list |
| the order of keys | `search`, by every function of the map | `Key::order`, and for a text key `compare_text` |
| "this pattern can fail" | the exhaustiveness check; the lowering, which must have somewhere to go | `usefulness`, asked once |
| "this name is looked at only" | the checker and the move check | the guard's own local, made by the resolver |

## Review Focus

Each states the expected result and where it is tested.

- **A guard that is false after its names were bound.** The lowering binds before it tests, copying an owned part's bits. Expected: nothing is dropped twice or lost, for a `String` in an owned local, in a temporary and in a `sink` parameter, whichever arm is taken. (Task 2)
- **A guard that leaves**: `return`, `?` or `break` in it. Expected: the matched value is dropped once, and the names not at all. (Task 2)
- **A guard that changes something else**, such as a counter or a moved local. The next arm starts from the join of two states: before the guard, where the pattern did not match, and after it, where it was false. Expected: a local moved in a guard is refused in the arms after, and dropped once where the pattern did not match; a local assigned only in a guard is not assigned in the arms after. (Task 2)
- **What is matched, where the pattern binds no name.** `Some(_) if { o = None; true }` has no view to protect `o`. Expected: refused, since the whole place is borrowed for the guard. (Task 2)
- **A guard that takes a name's address**, by a call or a closure. Expected: the arm's name has memory too. (Task 2)
- **The last arm has a guard**, legal only where earlier arms cover everything. Expected: it compiles, with the warning, and there is somewhere for a false guard to go. (Task 2)
- **A guard and a table or a `br3`.** Expected: adding a guard to one arm of a dense `match` or a `match` on a `Trit` keeps every answer. (Task 2)
- **Captures.** A closure around a `match` captures what only a guard or an `else` block uses, and a closure inside a guard works. (Tasks 1, 2)
- **Passes that find patterns by the blocks of expressions.** `note_lets` in `exhaust.rs` finds a `let` pattern through `inner_blocks`, and a statement's `else` block is in no expression unless it is held as one. Expected: a `let` pattern that can fail, inside an `else` block, is refused. (Task 1)
- **An `else` block that leaves**, as every one does. What was matched is dropped where the pattern failed, and must not be dropped again by the `return`, `break` or `continue`. (Task 1)
- **A view that outlives its value.** `let Some(x) = make() else ..` where `x` would view a temporary is refused as a tuple pattern's is; on a borrowed place `x` is a view for the rest of the block. (Task 1)
- **Depth.** A long run of `let .. else` statements costs no nesting, and deep ones inside each other stop at the parser's limit. (Task 1)
- **Memory that runs out while small blocks are free.** Expected: a large request succeeds if joining them makes room, and `try_reserve` gives `false` only after that was tried. (Task 3)
- **A piece that cannot be had.** With less memory left than 4,374 trytes, a small request still succeeds. (Task 3)
- **Growing where it is, once the lists are joined.** `heap_grow` finds no free neighbour while that neighbour is on a list. Expected: after joining it tries again to grow in place, before it asks for a new block. (Task 3)
- **A block that changes kind.** Growing from small to large and shrinking back, with requests of 485 and 486 trytes, which fall either side of the limit. Expected: contents kept, and memory given back is found again. (Task 3)
- **Values of no size in a map**, and a map whose `V` has a destructor. (Task 4)

---

One branch, one pull request. Each task ends with the workspace's three checks green. The tasks go on the branch in their order: Tasks 1 and 2 are compared with the library unchanged. Tasks 3 and 4 may be built meanwhile, each in a worktree of its own; the checks run again when they go on the branch, and Task 4's figures are taken after Task 3 is there.

### Task 1: The documents, and `let .. else`

**Files:** Modify `docs/tryst.md` (0.8: sections 2, 5, 8, 12, 16, 18), the design (the figures in decision 1 above, what follows from them, "map and set"), `CONTEXT.md`, `rust/tryst/src/{syntax,parse,resolve,walk,check,exhaust}.rs`, `check/{try_let,closure}.rs`, `flow/lower.rs`, `lower.rs`, `lower/matching.rs`; Create `rust/tryst/tests/let_else.rs`; Modify `AGENTS.md` (the test's line).

**Interfaces:** `Stmt::LetPat` gains `otherwise: Option<Expr>`, a `Block` expression. `Arm` gains `guard: Option<Expr>` in Task 2.

- [ ] **Step 1:** Compile every golden, and trylobite's Tryst trees, with the compiler before any change, and keep the output outside the repository.
- [ ] **Step 2:** Write the language table into the documents.
- [ ] **Step 3: Failing tests, run:** `Some(x)`, `Ok(x)`, a struct, a nested pattern and one with `|`; each way out (`return`, `break`, `continue`, `panic`, a `loop` without end); names used after it, one shadowing an earlier one, which the `else` block still sees; an `inout` place written through; a `String` moved out, and one not matched and dropped before the `else` block, in the order the drops print; in a closure, a generic function and a loop; `let None = e else ..` and a constant; `let x = if a { 1 } else { 2 };`, which stays a plain `let`; `let Point { x, y } = p;`.
- [ ] **Step 4: Failing tests, refused:** an `else` block that ends; a name of the pattern used in it; `let x = e else ..`, `let _ = e else ..`, `let mut x = e else ..`, `let Some(mut x) = ..`; `e` ending in `}`; a pattern that can fail without `else`, on its own and inside an `else` block; a view of a temporary; use of a moved part.
- [ ] **Step 5: Run** `cargo test -p detrytus-tryst --test let_else`: FAIL. **Step 6: Implement**, one pass after another in the order they run. After `let`, a lone name is read as today, and its expression too; if an `else` follows that, the name is read again as a pattern. Anything else after `let` is a pattern from the start, which one token of looking ahead tells. Where the pattern failed, `e`'s temporaries are dropped first and then no longer count as open while the `else` block is built; `if let` is no model, since it drops them after its `else`. **Step 7: Run**: PASS.
- [ ] **Step 8:** Compare with Step 1's output: byte-identical. **Commit** `docs: tryst.md 0.8` and `feat: let .. else`.

### Task 2: Match guards

**Files:** the same passes as Task 1, `resolve.rs` and `addressed` in `lower.rs` above all, and the depth count in `parse.rs`; Create `rust/tryst/tests/guards.rs`; Modify `tests/missing.rs` (guards leave it), `AGENTS.md`.

- [ ] **Step 1: Failing tests, run:** on a `Word`, a `Tryte`, a `Trit`, a `bool`, an enum, a tuple, a struct and a one-word struct; a guard that uses the arm's names, and one that does not; two arms with one pattern and different guards; every case in Review Focus; and a family from a fixed seed: arms of constants, ranges and `|` with guards on some, each compared at every value with the same thing written as `if`s.
- [ ] **Step 2: Failing tests, refused:** moving, changing or passing `inout` or `sink` a name in a guard; a local moved in a guard and used in a later arm; one assigned only in a guard and read in a later arm; changing or moving what is matched; a guard that is no `bool`; `if let` as a guard; a `match` whose guarded arms alone cover it, naming the missing case.
- [ ] **Step 3: Run** `cargo test -p detrytus-tryst --test guards`: FAIL.
- [ ] **Step 4: Implement.**
  - The resolver gives each name of a guarded arm a second local, which the guard's uses resolve to. One local will not do: `exclusive.rs` keeps one view for each and decides by its uses how long it lives, so uses in the arm would keep the guard's view alive.
  - The checker types it as a pattern's shared view that is not mutable, so the rules there are refuse what a guard may not do, in words of their own. No drop is made for it.
  - In the flow, a shared borrow holds the whole matched place while the guard runs, whether the pattern binds a name or not. The guard's locals have a scope that ends with it. The arm's are bound only on the way where it held, and the other way joins the one where the pattern did not match.
  - In the lowering, a guard's local has the home of the arm's; if the guard takes its address, the arm's needs memory too. A guarded `match` goes through `in_order` or `match_memory`, the guard between the test and the drops of `When::Bound`, its jump counted among the arm's tests by `after_arm`.
- [ ] **Step 5: Run**: PASS. **Step 6:** Compare with Task 1's output: byte-identical. **Commit** `feat: match guards`.

### Task 3: The heap's lists

**Files:** Modify `rust/tryst/src/library/heap.tst`, `rust/tryst/tests/{heap,whole}.rs` (`a_table_from_text` expects a heap smaller than a piece), `docs/tryst.md` (section 30, "The allocator").

- [ ] **Step 1:** Measure today's heap in Tryst itself, for Step 5: a program that keeps 20,000 blocks of mixed small sizes and frees and takes others, and trylobite's fsd and ipd benchmarks.
- [ ] **Step 2: Failing tests:** `a_small_block_is_found_at_once` (steps for one allocation with 100 and with 10,000 free blocks of other sizes, equal); `a_freed_small_block_is_the_next_of_its_size`; `small_blocks_are_joined_when_memory_runs_out`; `a_small_block_fits_where_a_piece_does_not`; `a_block_grows_into_small_blocks_when_memory_runs_out`; `a_block_grows_over_the_limit_and_back`; and a family from a fixed seed of takes, grows, shrinks and frees across the limit, every block's contents checked and no two overlapping. `LOOK`, which today's tests use to see the free list, joins the lists first; only tests of where a block lands move above the limit, and they keep what they assert.
- [ ] **Step 3: Run** `cargo test -p detrytus-tryst --test heap`: FAIL. **Step 4: Implement.** A small request takes from its list, or is cut from the piece in hand; what is left of a piece too small to cut from goes on the list of its size. When `tryst_brk` refuses, every list and the rest of the piece are given to `HEAP_GIVEN`, and the request is tried once more at its own size, `heap_grow` in place first. **Run**: PASS.
- [ ] **Step 5:** Step 1's program and benchmarks again. The figures go in CONTEXT.md, with the replay's; a benchmark that got slower, or a program that grew by more than a piece, is explained before going on.
- [ ] **Step 6: Commit** `feat: the heap keeps a list for each small size`.

### Task 4: The map and the text functions

**Files:** Create `rust/tryst/src/library/map.tst`, `rust/tryst/tests/map.rs`; Modify `rust/tryst/src/load.rs` (its list of files), `library/string.tst`, `tests/string.rs`, `tests/closures_check.rs` and `tests/options.rs` (their helpers look at the library's items too, and must look only at the program's), `docs/tryst.md` (sections 17 and 30), `AGENTS.md`.

- [ ] **Step 1: Failing tests:** every function in the tables above; a map against a plain list searched from the start, through a seeded run of inserts, `slot`s, removes and lookups, for keys of `Word`, `String` with characters of two trytes, and a pair; `V` of `()`, and of a type whose drop prints; a program's own `Key`; a program with its own `Key`, `OrdMap` or `trim` keeps them; the text functions at the empty text, the whole text, one longer than the text, and a match that overlaps itself.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement.** **Step 4: Run**: PASS. A program that uses no map has no map code, as `a_program_with_no_heap_has_no_heap_code` tests for the heap.
- [ ] **Step 5: Measure** steps for 1,000, 10,000 and 30,000 keys, put in and found, for `Word` and `String`, scattered and in order, with the trytes moved, which steps do not show. The figures go in CONTEXT.md.
- [ ] **Step 6: Commit** `feat: an ordered map, and functions on text`.

### Task 5: trylobite with it, and the pull request

- [ ] **Step 1:** In a scratch copy, trylobite's servers, programs and kernel built with this compiler, and its full suite run on them. A name of its own that now meets one of the library's is reported.
- [ ] **Step 2:** One pass of the Rust compiler, or the assembler's reader of operands, written in Tryst as a trial and thrown away, about 200 lines. It says whether guards, `let .. else`, the map and the text functions are what a port needs, before the assembler's plan is written. What is missing goes in the pull request and is not added here.
- [ ] **Step 3:** The three checks, each its own command. The over-engineering review, and a fresh reviewer on the whole diff, first of all on moves and drops around a false guard, and on every use of the heap's lists being under `HEAP_LOCK`, which no test here can show; each finding comes with a test that fails before its fix, and the fixes get a review of their own.
- [ ] **Step 4:** Open the pull request, "Tryst stage 5, part 1: the ground", with the figures from Tasks 3 and 4, and stop for the owner's merge.

trylobite takes the new heap when its `detrytus.rev` moves, in a pull request of its own there.

## What the trial port found (2026-12-31)

About 600 lines of the assembler's reader (lines, operands, tokens, constant expressions) written in Tryst and thrown away. On the repository's own assembly and on up to 56,140 lines that the compiler made, it gave the same as the Rust code. Guards, `let .. else` and the text functions were enough. For part 2's plan:

- **Names want a hash table.** A 60-line one over a single `String` in place of `OrdMap[String, Word]` took parsing from 394.9 M steps to 275.0 M. The map also searches twice for a new name.
- **Dropping a `Vec` of plain values walks each element,** about 9 instructions for nothing. A builtin that says whether a type needs dropping would end that.
- **Offsets, not views.** Compact structures need where a trimmed text starts and ends, which `trim` does not say.
- **`r-1` is a register's name or an expression,** and only the instruction's operand tells which. The port does not read it as a register yet.
- **Also needed:** lower case, numbers in base 3 and 16 and past a `Word`, hexadecimal output.
- **Steps** (MEASURED): 1.27 for a host instruction on the same algorithm, 0.55 to 0.79 on the whole parse, since the structures are smaller. Encoding and layout are not measured.
- **Memory** (MEASURED): 42 trytes of heap a line, and 30 of source text. At 280,000 lines that is about 20 M trytes (REASONED), before addresses, sections and the image.
- **Idioms to know:** `let n = self.x` moves, so write the path out or pass it on; a method that changes its value needs a name for it; the text being read stays outside the structure being filled; no iterator can hand out slices, so loop on offsets.
- **Messages that mislead:** a constant by its path in a pattern (`m::K`), `if let P = a && c`, and `m.values_mut()[0] += 1`.
