# `fence.i` by revalidation Implementation Plan (#203 PR 3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A `fence.i` under threads clears only the fencing hart's own
lookaside and keeps the shared store; a block found in the store is
checked against what the hart fetches now before it is kept.

**Architecture:** In `Jit::run`, a moved `code_drops` calls a new
`forget_all` in place of `retire_all`. Each `Block` keeps the pcs of its
instructions; `miss`, on `Visit::Found(Some(block))`, re-fetches each pc
with `Hart::jit_fetch` and compares `d.word` and `advance`, retiring the
page's set on a mismatch. The block-entry (hit) path does not change.

**Tech Stack:** Rust (workspace in `rust/`), Cranelift JIT, detrytus's
parallel mode.

**Spec:** `docs/superpowers/specs/2026-12-19-shared-jit-design.md`:
"Eelco decided, for PR 3", "### PR 3: `fence.i` by revalidation", and
Tests "PR 3". Read all three.

## Global Constraints

- The block-entry path in `Jit::run` (the `code_writes` load, the
  `look` lookup and the call) gains no load, compare or barrier.
- A mismatch retires the page's set (`store.sets.retire`); it counts no
  code write.
- Rounds mode is unchanged: `STALE_CODE` is false there and `run` never
  sees `code_drops` move.
- `BLOCKS_MAX`, a new RAM and a counted code write keep their present
  behaviour (`retire_all`, `refresh`).
- MSRV 1.97; build and test with toolchain 1.100.1
  (`~/.rustup/toolchains/1.100.1-aarch64-apple-darwin/bin` first on
  PATH); clippy on stable; `cargo -j 2`.
- Gates, each by its own exit code, never through a pipe: `cargo test
  -j 2 --locked` (workspace), `cargo test -j 2 --locked --release -p
  detrytus-parallel --lib -- --show-output` (guest litmus guard),
  `cargo test -p detrytus-parallel --test jit` 20 runs, `cargo clippy
  --all-targets -- -D warnings`, `cargo fmt --check`, and the three
  Miri runs in `.github/workflows/miri-fast.yml`.
- Every new test is seen failing first, for its stated reason.
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- No em-dashes in docs or comments.

## Review Focus

1. A key another hart is compiling when this hart fences: the hart
   waits on the claim, then gets `Found` and checks the block like any
   other (covered by Task 1's threaded-safe path; reviewer to trace).
2. A block's pc that no longer fetches after a fence (`jit_fetch`
   returns `None`): interpret this time, keep the set, no panic
   (Task 1, test `a_found_block_whose_code_no_longer_fetches_is_left_to_the_interpreter`).
3. `Found(None)` (nothing compiles at the key): kept as now, no fetch.
4. `BLOCKS_MAX` after many fences: `forget_all` empties the lookaside,
   the store's `blocks()` still bounds the store (`miss`).
5. A block this hart compiled before its fence, found after it: checked
   like another hart's (the best-effort test covers it).

---

### Task 1: Revalidation and a store-keeping `fence.i`

**Files:**
- Modify: `rust/jit/src/lib.rs` (`Block`, its construction near :1365,
  `forget_all` beside `retire_all` near :759, `miss`'s `Visit::Found`
  arm, `run`'s `code_drops` branch near :1555, the fake `Block`s in the
  unit tests near :1862)
- Test: `rust/jit/tests/port_like.rs`

**Interfaces:**
- Produces: `struct Block<M> { f, insns, pcs: Box<[i64]>, _tables, _code }`
  (`pcs[i]` is the pc of `insns[i]`); `fn forget_all(&mut self)`;
  `fn current(hart: &mut Hart, bus: &mut M, block: &Block<M>) -> Option<bool>`
  (`Some(true)` all alike, `Some(false)` a word or advance unlike,
  `None` a pc that does not fetch).

- [ ] **Step 1: Write the failing tests** in `port_like.rs`, using
  `PortLike`, `Hart`, `Jit::<PortLike>::sharing(Arc::clone(&store))`
  with `let store = Arc::new(CodeStore::<PortLike>::new(1));`, and the
  source of `fence_i_drops_compiled_code_the_best_effort_missed`
  (`top: addi a0, a0, 1 / fence.i / wfi`).

  - `a_fence_i_keeps_the_store`: JIT A on hart a runs `top` (1 step,
    `a.compiles() == 1`); hart a steps the `fence.i`; A runs `top`
    again and JIT B on a fresh hart b runs `top`. Assert
    `a.compiles() == 1`, `b.compiles() == 0`, and both harts' `a0`
    went up by 1 a run.
  - `a_block_whose_words_changed_uncounted_is_not_taken_after_fence_i`:
    as the best-effort test (`memory.misses = true`), then after the
    `fence.i` run `top` twice. Assert `a0` gains 100 each run, and the
    JIT compiled the new code: `jit.compiles() == 2` after the second.
  - `a_block_another_hart_compiled_from_old_words_is_not_taken`:
    `memory.misses = true`; JIT A on hart a compiles `top`; poke
    `addi a0, a0, 100` over it (as the best-effort test); a fresh hart
    b, whose JIT B shares the store and which has never decoded `top`,
    runs `top`. Assert hart b's `a0 == 100`.
  - `a_found_block_whose_code_no_longer_fetches_is_left_to_the_interpreter`:
    compile `top` with JIT A; make `top`'s word fail to fetch for hart
    b (a slot of `-1`, or `top` unmapped for b, whichever `PortLike`
    allows: `jit_fetch` returns `None` for `low(pc, 1) == -1`); JIT B
    runs it. Assert `run` returns 0 (left to the interpreter) and does
    not panic, and `store` still finds A's block for hart a afterwards
    (`a.compiles()` stays 1 on a re-run).

- [ ] **Step 2: Run them and see each fail for its reason**

  Run: `cargo test -j 2 -p detrytus-jit --test port_like`
  Expected: the first fails on `a.compiles() == 2` (retire on fence);
  the third on `a0 == 1` (the old block taken); the second may pass
  today (retire_all recompiles); note which, and why, in the report.
  If the fourth cannot be built with `PortLike` as it is, say so in the
  report and add the smallest hook to `PortLike` that makes it.

- [ ] **Step 3: Give `Block` its pcs** from `gather`'s `(pc, Insn)`
  list where `insns` is built (:1079); the unit tests' fake blocks get
  `pcs: Box::new([])` or the one pc they use.

- [ ] **Step 4: Implement `current` and use it in `miss`.** On
  `Visit::Found(Some(block))`, after the found check and before
  `sync_instructions`: `Some(false)` forgets the page, retires the set
  and returns false; `None` returns false and keeps the set; `Some(true)`
  goes on as now. `Found(None)` is not checked. Comment why it is exact
  (spec, "Why it is exact for the contract").

- [ ] **Step 5: Implement `forget_all`** (the lookaside, `local` and
  `cold` go, `dropped` counts the blocks; the store is not touched) and
  call it from `run`'s `code_drops` branch in place of `retire_all`.
  Update the comments there and on `code_drops` (the field) to match.

- [ ] **Step 6: Run the tests**

  Run: `cargo test -j 2 -p detrytus-jit` and
  `cargo test -j 2 -p detrytus-jit --test port_like`
  Expected: all pass, `fence_i_drops_compiled_code_the_best_effort_missed`
  included.

- [ ] **Step 7: Check the revalidation is load-bearing.** Make
  `current` return `Some(true)` always, run `port_like`, and see
  `fence_i_drops_compiled_code_the_best_effort_missed` and
  `a_block_another_hart_compiled_from_old_words_is_not_taken` fail;
  restore. Record the output in the report.

- [ ] **Step 8: Gates** (Global Constraints), then commit:
  `jit: a fence.i keeps the shared store; found blocks are checked against the hart's code (#203 PR 3)`.

### Task 2: Threads, and the docs

**Files:**
- Test: `rust/parallel/tests/jit.rs`
- Modify: `docs/platform.md` (the paragraph at :574-607),
  `CONTEXT.md` (a new dated entry for PR 3, after PR 2's),
  `rust/jit/src/lib.rs` comments that say a `fence.i` retires the
  store (grep `fence.i`), `AGENTS.md` if it says so

**Interfaces:**
- Consumes: Task 1's behaviour; `run(program, harts, threads)` and
  `one_loop(harts)` in `jit.rs`.

- [ ] **Step 1: Write the failing test**
  `harts_that_fence_between_runs_of_a_loop_compile_it_once`: a
  `fencing_loop(harts)` like `one_loop(harts)` with `fence.i` before
  `addi s2, s2, -1`. Run it at 1 hart and at 3; assert each ends
  `Ended::Exit(0)`, every hart's `compiled > 100_000`, and
  `together < 2 * alone`, where `alone` is the 1-hart fencing run's
  compiles and `together` the 3-hart run's sum. Also assert the 1-hart
  fencing run compiles less than twice `one_loop(1)`'s.

- [ ] **Step 2: Run it against the base** (a scratch `--detach`
  worktree at eda4cae with the test copied in; no `git stash`) and see
  it fail on the compile counts; then run it on the branch and see it
  pass.

  Run: `cargo test -j 2 -p detrytus-parallel --test jit harts_that_fence`

- [ ] **Step 3: Docs.** platform.md: a `fence.i` drops the hart's own
  lookaside and keeps the store; a block found in it is checked against
  the hart's current code before it runs; a mismatch retires the page's
  set. Remove "retires every page's set in the store" and the clause
  about other harts keeping blocks until a `fence.i` retired them.
  CONTEXT.md: PR 3's entry with the decisions, the tests, and
  "Measurements: to follow" (Task 3 fills it). Labels MEASURED, TRACED,
  REASONED as in PR 2's entry.

- [ ] **Step 4: Gates**, then commit:
  `docs: a fence.i keeps the store, and found blocks are checked (#203 PR 3)`
  (with the test, if it went in this task).

### Task 3: Measurement (controller)

- [ ] **Step 1:** In a scratch trylobite worktree at main, add
  trylobite#278's stopgap, a `fence.i` on every dispatch, in the
  kernel's dispatch path; build its image with
  `TRYFS_TIME=1767225600`. Never committed.
- [ ] **Step 2:** Matched release builds: base (eda4cae), a control copy,
  and PR 3. #328 harness (`c203/bench203.py`, `small`, 8 clients,
  30 s warm-up, 10 s window, 3 rounds, h1 and h6, snap and nosnap) on
  the stopgap image and on the unpatched image, laptop then coruscant.
- [ ] **Step 3:** trylobite's benchmark, rounds mode both layouts and
  `--threads` at 1, 3 and 6 harts: steps identical; host instructions
  (`/usr/bin/time -l`) within noise of base in rounds mode.
- [ ] **Step 4:** Coruscant: workspace tests and the release litmus.
- [ ] **Step 5:** Write the numbers into CONTEXT.md, replacing
  "Measurements: to follow"; commit.
