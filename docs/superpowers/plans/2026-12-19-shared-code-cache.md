# Shared code cache (#203 PR 2) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One store of compiled code for the whole machine. Harts compile each hot block once, count visits together and start warm. Retired code is freed when the last hart lets go of it, which also fixes #206.

**Architecture:** A new `store` module in detrytus-jit holds page code sets (one per physical page: its count of code writes, visit counts, blocks and the Cranelift module) in maps sharded by page under mutexes. Each `Jit` keeps a private lookaside from key to `Arc<Block>`, so a hit reads nothing other harts write. Compiled code is freed by reference counting: each block holds an `Arc` to its module's owner, whose `Drop` runs `free_memory`. Rounds mode goes through the same path with a store of its own. Parallel mode's `Shared` holds one store for every hart life.

**Tech Stack:** Rust 1.100.1, Cranelift 0.138 (cranelift-jit), std `Mutex`/`Arc`/atomics, Miri (nightly-2026-12-13).

**Spec:** `docs/superpowers/specs/2026-12-19-shared-jit-design.md` (PR 2 and its memory-ordering section). Eelco's calls of 2026-12-19 override the spec where they differ:
1. Reclamation is `Arc` refcounting, not epoch slots.
2. A `fence.i` that dropped the hart's decoded code retires the whole store.
3. Rounds mode uses the same store and lookaside path, with a private store.
4. #206 folds into this PR.

**Note, 2026-12-19, after Tasks 1 to 3:** two parts of this plan were superseded during the build, and the tasks below are left as written. (1) Task 1's `try_lock` and `Busy` decline of a set whose lock is held, and its test `a_busy_set_declines`, gave way to a per-key claim with the compile outside the set's lock, where a visit to the key being compiled waits (Review Focus 2 as it was written no longer holds). Harts that declined interpreted for the whole of a compile and broke the release guest-litmus guard. (2) The adopt check was added: a hart new to a page checks a set another hart made against the page's count of code writes, and retires it on a mismatch. The spec's Decided section records both.

## Global Constraints

- Rust only. detrytus-core gains no dependencies; detrytus-jit gains no new crates (std sync, the existing `FastMap`).
- `opt_level` stays `none` (lib.rs's settings, unchanged).
- #114's rules for stores to code under threads hold unchanged: `fence.i` is the contract; the global invalidation is a best effort; marks protocol untouched.
- Hit path (`run` with the key in the lookaside): no new load of anything another hart writes, no lock, no atomic RMW. The global `code_writes` load per block stays the only shared read.
- Rounds mode: steps and output identical to the base; only counts of compiled instructions may change.
- `--stats` per-hart `compiles` = blocks this hart compiled; per-hart `drops` = compiled blocks this hart dropped from its lookaside (as stale, at a `fence.i`, a new RAM, or past `BLOCKS_MAX`). Goldens change only if a value changes.
- Gates, each by its own exit code, never piped: `cargo test -j 2`, `cargo clippy -j 2 --all-targets -- -D warnings`, `cargo fmt --check`. Toolchain `~/.rustup/toolchains/1.100.1-aarch64-apple-darwin/bin`; clippy from `stable-aarch64-apple-darwin`.
- Miri: `cargo +nightly-2026-12-13 miri test ...`.
- Each new test is seen to fail for its reason before the code that passes it.
- Docs and comments: no em-dashes; claims labelled MEASURED, TRACED or REASONED where they are claims.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **A hart compiling from stale decoded words into a set that claims to be newer.** Hart F creates P's set with settled count w. Hart G has not yet seen the write that w includes, so G's decode cache still holds the old words, and G compiles them into the set. That stale block would then outlive the write. Before gathering, the compiling hart must read `code_writes_settled_on(page)` itself, with Acquire, and compile only if it equals `set.writes`. If it does not, the hart retires the set and declines. Pinned by a test in Task 2, `a_set_made_before_a_write_is_not_compiled_into_after_it`.
2. **Lock order and claims.** A shard lock is never taken while a set lock is held. A visit to a set whose lock is held (a compile in progress) declines (`try_lock`) instead of waiting. Retiring takes the shard lock, then the set lock. Pinned in Task 1 (`a_busy_set_declines`) and by the threaded stress test in Task 3.
3. **A retired set still in a hart's local map** must not be compiled into or counted against again. Visit returns `Retired`, and the hart fetches the page's current set. Pinned in Task 1 (`a_retired_set_answers_retired`).
4. **Rounds-mode cost of visits through a mutex.** Each visit to code not yet compiled now locks its set. The Task 5 measurement must show the tryte and packed rounds benchmarks no slower in instructions. If they are slower, the fallback is a local visit batch flushed to the set on reaching the threshold, which needs a ruling.
5. **Code freed under a running block.** A lookaside holds `Arc<Block>`, and the block holds `Arc<Code>`, so a hart inside a block keeps its module alive even if the set was retired and every other hart let go. Pinned by the Miri model in Task 1 (`retired_code_is_freed_after_the_last_holder`), which must report a use after free when retiring frees early.

---

### Task 1: The store, modelled under Miri

**Files:**
- Create: `rust/jit/src/store.rs`
- Modify: `rust/jit/src/lib.rs` (`mod store;`)
- Modify: `.github/workflows/miri-fast.yml`: its paths already cover `rust/jit/src/**`; add a step `cargo "+$NIGHTLY" miri test -p detrytus-jit --lib store::` named "The shared code store, modelled".

**Interfaces:**
- Produces (crate-private, generic so Miri runs it without Cranelift):
  - `pub(crate) struct Store<B, K>`: `new(hot: u32) -> Self`; `hot(&self) -> u32`; `set(&self, page: i64, writes: impl FnOnce() -> u64) -> Arc<PageSet<B, K>>` (get the page's current set, or make one with `writes()` read under the shard lock); `retire(&self, set: &Arc<PageSet<B, K>>) -> bool` (unlink only if the map still holds this very set (`Arc::ptr_eq`), mark it retired; true if this call retired it); `retire_all(&self)`; `blocks(&self) -> usize` (compiled blocks in live sets, kept in an `AtomicUsize`).
  - `pub(crate) struct PageSet<B, K>`: pub fields `page: i64`, `writes: u64`; `visit(&self, key: (i64, i64)) -> Visit<'_, B, K>`.
  - `pub(crate) enum Visit<'a, B, K> { Found(Option<Arc<B>>), Cold, Busy, Retired, Claim(Claim<'a, B, K>) }`. `Found(None)` means nothing compiles at the key. `Claim` is returned by the visit that reaches `hot`, holding the set's lock.
  - `pub(crate) struct Claim<'a, B, K>`: `kit(&mut self) -> &mut K` (per-set compile state; the real one is the module owner); `publish(self, key, block: Option<B>) -> Option<Arc<B>>` (inserts, removes the key's visits, counts the block in the store's `blocks`); `decline(self)` (releases without publishing).
  - Shards: 64, chosen by `page` hashed. `K: Default`.

- [ ] **Step 1: Write the failing tests** in `store.rs` `#[cfg(test)] mod tests`. Each one is small enough for Miri; threads use `std::thread::scope`.
  - `a_set_is_made_once_per_page`: two threads call `set(5, || 7)` and get sets that are `Arc::ptr_eq`. `writes == 7`.
  - `visits_reach_hot_once_and_one_thread_claims`: `hot = 3`, with 3 threads each visiting one key once. Exactly one gets `Claim`, and after it publishes `Some(b)` a fourth visit is `Found(Some(_))`.
  - `a_busy_set_declines`: while a `Claim` is held, a visit from another thread returns `Busy`.
  - `a_retired_set_answers_retired`: after `retire`, a visit through an old `Arc` returns `Retired`, and `set(page, ..)` makes a new set (not `ptr_eq`).
  - `retire_unlinks_only_the_set_it_was_given`: retire set S1, make S2, then call `retire(&S1)` again. It returns false and S2 is still the page's set.
  - `retired_code_is_freed_after_the_last_holder`: B is a payload whose `Drop` bumps a shared `AtomicUsize` and which holds a `Box<u64>`. Thread A holds `Arc<B>` from `Found` and reads its box in a loop, while thread R retires the set. The drop count is 0 while A holds it and 1 after A drops it. `retire_all_retires_every_set` likewise for `retire_all`, and `blocks()` returns to 0.
- [ ] **Step 2: Run them and see them fail** (`cargo test -j 2 -p detrytus-jit --lib store::`: no `Store`).
- [ ] **Step 3: Implement `Store`, `PageSet`, `Visit`, `Claim`** per the interfaces. A set's state is one `Mutex<Inner { retired: bool, blocks: FastMap<key, Option<Arc<B>>>, visits: FastMap<key, u32>, kit: K }>`. `visit` uses `try_lock`; `WouldBlock` gives `Busy`. Recover a poisoned lock with `into_inner`, as parallel mode does.
- [ ] **Step 4: Run the tests natively, then under Miri.** Both pass: `cargo +nightly-2026-12-13 miri test -p detrytus-jit --lib store::`.
- [ ] **Step 5: See the model catch an early free.** Temporarily make `retire` drop the set's blocks through `ManuallyDrop`/`ptr::read` so the payload is freed while A holds it. Miri must report UB. Revert, and record the Miri error line in the task report.
- [ ] **Step 6: Commit** `jit: a store of compiled code shared between threads, modelled under Miri (#203)`.

### Task 2: The JIT on the store, and freed code (#206)

**Files:**
- Modify: `rust/jit/src/lib.rs` (`Jit`, `Block`, `PageCode` replaced, `refresh`, `track`, `add`, `compile`, `run`, crate doc)
- Create: `rust/jit/tests/shared.rs`
- Modify: `AGENTS.md` (test table: `shared.rs`)

**Interfaces:**
- Consumes: Task 1's `Store`, `PageSet`, `Visit`, `Claim`.
- Produces:
  - `pub struct CodeStore<M>`, a newtype over `Store<Block<M>, Kit<M>>`. `CodeStore::new(hot: u32) -> Self`; `pub fn live_modules(&self) -> usize` (count of `Code` not yet freed, kept in an `Arc<AtomicUsize>` each `Code` holds).
  - `Jit::sharing(store: Arc<CodeStore<M>>) -> Self`. `Jit::new()` and `Jit::with_threshold(hot)` build a private store, so their behaviour is unchanged.
  - `struct Code { module: Mutex<Option<(JITModule, Helpers)>>, live: Arc<AtomicUsize> }`, whose `impl Drop` runs `free_memory` and decrements `live`. `Kit<M> = Option<Arc<Code>>`. `Block<M>` gains `_code: Arc<Code>`.
  - `unsafe impl Send + Sync for Block<M>`, with a SAFETY comment: code and tables are immutable after publish, and `tlut` tables are owned (#173). If `JITModule: Send` does not hold, also `unsafe impl Send for Code`, with a SAFETY comment. Check it first with a static assertion.
  - `fn sync_instructions()`: `isb` on aarch64 (`asm!`, `nostack, preserves_flags`), `__cpuid(0)` on x86_64, otherwise a compiler fence. Called once each time a block another call compiled enters this hart's lookaside (the `Found` path), never on a hit.
- Per-hart state replacing `blocks`, `visits` and `code`:
  - `look: FastMap<(i64, i64), Option<Arc<Block<M>>>>`;
  - `local: FastMap<i64, Local { set: Arc<PageSet<..>>, keys: Vec<key> }>`.
- `refresh` on a moved count: Acquire fence as today. For each local page whose `code_writes_on(page) != set.writes`, drop its keys from `look` (counting `drops`), call `store.retire(&set)`, and drop `local`.
- Past `BLOCKS_MAX` (`store.blocks()`, or `look.len()`): `retire_all` and clear this hart's state.
- `fence.i` (`code_drops` moved) and a new RAM id: `store.retire_all()` and clear this hart's state.
- Miss path in `run`, out of line as `add` is today: get or make `local[page]` via `store.set(page, || bus.code_writes_settled_on(page))`, then `visit`:
  - `Found`: insert into `look` and call `sync_instructions`;
  - `Cold` or `Busy`: break (the interpreter runs);
  - `Retired`: replace `local[page]` and break;
  - `Claim`: read `bus.code_writes_settled_on(page)`. If it is not `set.writes`, `decline` and `store.retire`, then break. Otherwise gather, compile into `kit` (making `Code` if `None`), `publish`, insert into `look`, and count `compiles`.

- [ ] **Step 1: Write the failing tests** in `rust/jit/tests/shared.rs`, using rounds-mode machines and helpers in the style of `reuse.rs`/`same.rs`.
  - `two_jits_on_one_store_compile_a_loop_once`: two machines share one `Arc<CodeStore<Bus>>` over the same image. The first runs a hot loop and has `compiles() > 0`. The second, on the same RAM, then runs it with `compiles() == 0`, its results equal and its compiled steps > 0.
  - `code_is_freed_when_its_last_holder_lets_go` (#206): one `Jit` with a private store compiles a loop, so `live_modules() > 0` through a kept `Arc<CodeStore>` made with `sharing`. Drop the jit and the machine, then the store: the count (read from a clone of `live`, exposed for tests) is 0. Rewrite the loop's page with another jit alive, run again, and the old module's count is released.
  - `a_set_made_before_a_write_is_not_compiled_into_after_it` (Review Focus 1): in a single thread with two jits on one store and `hot = 2`, jit A visits key k once, making the set with settled count w. Rewrite one word of k's page through the bus, so the count is w + 1. Jit B visits k: its settled read differs, so B declines and retires the set. The next run compiles the new words, and the result is the new code's.
  - The existing `same.rs`, `packed.rs`, `port_like.rs`, `reuse.rs` and lib tests pass unchanged, in particular `fence_i_drops_compiled_code_the_best_effort_missed`.
- [ ] **Step 2: Run them and see them fail** (`cargo test -j 2 -p detrytus-jit --test shared`: no `CodeStore`).
- [ ] **Step 3: Implement** per the Interfaces above. Update the crate doc's paragraph on blocks and drops: one store per machine, a lookaside per hart, a `fence.i` retires every page.
- [ ] **Step 4: Run the jit crate's tests, then the gates:** `cargo test -j 2 -p detrytus-jit` passes; `cargo test -j 2`, clippy and fmt pass.
- [ ] **Step 5: Commit** `jit: harts share compiled code through one store; code is freed by its last holder (#203, #206)`.

### Task 3: Parallel mode shares one store

**Files:**
- Modify: `rust/parallel/src/lib.rs` (`Shared.jit`, `use_jit`, `live`, module doc lines 16-17)
- Modify: `rust/parallel/tests/jit.rs`
- Modify: `rust/cli` goldens only if a recorded value changes (`DETRYTUS_UPDATE_GOLDEN=1`, then review the diff).

**Interfaces:**
- Consumes: `CodeStore<Port>`, `Jit::sharing`.
- Produces: `Shared.jit: Option<Arc<CodeStore<Port>>>`, made in `Parallel::use_jit(hot)`. `live` builds `Jit::sharing(Arc::clone(store))`. `Report` is unchanged in shape.

- [ ] **Step 1: Write the failing tests** in `rust/parallel/tests/jit.rs`, using its `run` and `START_TWO`.
  - `harts_running_one_loop_compile_it_once`: 3 harts run the same loop of 50,000 iterations. Sum `compiles` over harts, ≤ the 1-hart run's total for the same program plus the per-hart start and stop code. Each hart's `compiled > 100_000` where the loop is its work.
  - `a_hart_started_after_another_ran_its_code_compiles_none_of_it`: hart 0 runs `work` hot, then starts hart 1 at `work`. `compiles[&1] == 0` and `compiled[&1] > 100_000`.
  - `a_page_rewritten_again_and_again_while_others_run_it`: hart 0 alternates the routine's `addi a0, zero, 1` and `2` many times (200). Each time it stores, then `fence w, w` and bumps a generation word. Harts ±1 call the routine in a loop and check that every `a0` is 1 or 2. At the end, after reading the last generation and a `fence.i`, each hart's result is the last version written. `Ended::Exit(0)`.
  - Existing tests pass, with these expectations:
    - `a_code_write_on_one_page_keeps_other_harts_code_from_other_pages`: drops stay 1 per hart (their lookaside entry);
    - `fence_i_after_another_harts_code_write_runs_the_new_code`: unchanged.
- [ ] **Step 2: Run them and see the first two fail** (on the base each hart compiles its own copy). The stress test may pass on the base; record that.
- [ ] **Step 3: Implement** the wiring. The module doc says each hart has a lookaside of its own over one store of compiled code shared by every hart and every hart life.
- [ ] **Step 4: Run the gates:** `cargo test -j 2` (all crates, CLI goldens included), clippy, fmt. Miri: `cargo +nightly-2026-12-13 miri test -p detrytus-parallel --lib page_pointers` still passes.
- [ ] **Step 5: Commit** `parallel: every hart and hart life shares one code store (#203)`.

### Task 4: Docs and the spec

**Files:**
- Modify: `docs/superpowers/specs/2026-12-19-shared-jit-design.md`: under Decided, Eelco's four calls of 2026-12-19 (Spec header above). In PR 2's memory-ordering section, replace epoch steps 1 to 4 with the Arc argument:
  - a running block holds its lookaside's `Arc`;
  - retiring unlinks;
  - the last drop frees;
  - a parked hart keeps retired code alive until it wakes (memory only).
  Add the compile-time settled check (Review Focus 1).
- Modify: `docs/platform.md` ("Code written at run time"; the JIT bullet under `run --threads`): one code store for the machine; a `fence.i` retires every page's code.
- Modify: `CONTEXT.md`: an entry for PR 2 with the decisions, the measured results from Task 5, and #206 fixed.

- [ ] **Step 1: Write the doc changes.** No em-dashes, and claims labelled.
- [ ] **Step 2: Check them:** `cargo test -j 2 -p detrytus-core --test spec_sync`, if it covers platform.md, passes.
- [ ] **Step 3: Commit** `docs: the shared code cache (#203 PR 2)`.

### Task 5: Measure (controller, not a subagent)

Matched release builds, base `1aa3b18` and this branch plus a control copy of the base, each in its own worktree and target directory. Run them interleaved and take medians. The laptop needs Syncthing paused (Eelco does it); then run the same on coruscant (`/bcachefs/proj_detrytus_tests`).

- [ ] **Step 1: The #328 harness** (`small`, 8 clients, 30 s warm-up, medians of 3) at 1 and 6 harts, with and without an exec before the window. Targets:
  - compiles in the no-exec window at 6 harts near 1 hart's (about 22, against 200 to 280);
  - time from a program's start to steady throughput at 6 harts;
  - 1 hart no slower.
- [ ] **Step 2: No slower elsewhere:**
  - trylobite's benchmark and boot, tryte and packed, JIT and `--no-jit`, with `--threads` at 1, 3 and 6 harts;
  - instructions and cycles against base and control;
  - steps and output identical in rounds mode.
- [ ] **Step 3: Full test suite on coruscant** (system cargo 1.100.1).
- [ ] **Step 4:** Record the numbers in CONTEXT.md (Task 4's entry) as a new commit.
