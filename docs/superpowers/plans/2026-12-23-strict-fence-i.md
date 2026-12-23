# Strict fence.i Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `run --strict-fence-i`, under which a hart keeps the code it decoded until its own `fence.i` (or the decode cache's cap), so trylobite#278 can have a test that fails without the fence.

**Architecture:** One flag on `Bus`, read in two places: `Bus::fence_i` returns it, and `Hart::fetch_miss`, on a moved code-write count, resyncs without clearing when it is set (through a new `Memory` method, default false). The CLI sets it as it sets `latency`, and refuses it with the JIT on and with `--threads`. The conformance harness gets a matching case key.

**Tech Stack:** Rust (detrytus workspace: `rust/core`, `rust/cli`, `rust/conformance`), TOML golden and conformance cases.

**Spec:** `docs/superpowers/specs/2026-12-20-strict-fence-i-design.md`

## Global Constraints

- Default runs unchanged: instant invalidation, and no cost beyond noise. The only default-path change is one flag test on `fetch_miss`'s moved-count branch (`#[cold]`).
- The JIT is untouched. Strict is refused with the JIT on: "pass --no-jit with --strict-fence-i: the JIT's lookaside is shared by all harts".
- Strict is refused with `--threads`.
- `debug` does not take the flag.
- Own stores, other harts' stores and DMA (`dma_in`, `dma_page_in`) keep counting code writes as today; strict changes only who drops on a count.
- The cap clear in `fetch_miss` stays as it is.
- `Port` (parallel mode) and test memories keep the default (false).
- Every new test is watched failing before the code that passes it.
- Toolchain: `~/.rustup/toolchains/1.100.1-aarch64-apple-darwin/bin` first on PATH; cargo `-j 2`; gates checked by their own exit codes, not through pipes.
- No em-dashes in code comments or docs.

## Review Focus

1. **A store over a word the hart decoded, then the hart's own `fence.i`, then a second store before it fetches:** the hart must read the second store's word (its decode was dropped, so nothing is stale). Pinned in Task 1, `a_strict_hart_reads_ram_after_its_fence_i`.
2. **The hot path after a resync:** once `fetch_miss` adopts the new count without clearing, later fetches must hit the old decode, not loop through `fetch_miss` (a forgotten `code.writes = writes` would make every fetch cold and still pass the value tests). Pinned in Task 1 by `a_strict_hart_keeps_a_word_it_decoded_across_its_own_store` stepping the stale word twice before the fence.
3. **`--profile` with `--strict-fence-i`:** `--profile` already forces `--no-jit`, so the pair must be accepted, not refused. Pinned in Task 2's golden case `strict fence.i takes a profile`.
4. **`--strict-fence-i --threads --no-jit`:** refused for `--threads`, not for the JIT. Pinned in Task 2's golden case.
5. **A default run of the Task 2 program:** must give the new code without the fence, proving default behaviour is unchanged on the very program that shows strict. Pinned in Task 2's golden case `without strict fence.i a store by another hart is seen at once`.

---

### Task 1: Core rule, and the conformance key

**Files:**
- Modify: `rust/core/src/memory.rs` (the `Memory` trait, beside `fence_i`, about line 183)
- Modify: `rust/core/src/bus.rs` (struct `Bus` fields about line 184; `Bus::with_ram` initialiser about line 338; `Memory for Bus<R>::fence_i` about line 803; `mod tests`)
- Modify: `rust/core/src/hart.rs` (`fetch_miss`, lines 810-823)
- Create: `rust/core/tests/strict_fence_i.rs`
- Modify: `rust/conformance/tests/conformance.rs` (key list about line 92, the case struct about line 63, its parse about line 247, the machine set-up about line 428)
- Modify: `conformance/README.md` (key table, after `device_latency`)
- Modify: `conformance/cpu/memory.toml` (a case after "a store to code already run changes what runs next")

**Interfaces:**
- Produces: `pub strict_fence_i: bool` on `Bus<R>`, default false, doc comment naming `run --strict-fence-i`.
- Produces: `fn strict_fence_i(&self) -> bool { false }` as a provided method on `trait Memory`, doc: whether a hart keeps the code it decoded across code writes, until its `fence.i` or the cap; read only on `fetch_miss`'s cold path. `Bus<R>` overrides it to return the field.
- Produces: `Bus<R>::fence_i` returns `self.strict_fence_i` (keeps `#[inline]`); update its doc and the trait `fence_i` doc ("False where ... seen at once") to say strict is when it is true.
- Produces: conformance key `strict_fence_i` (boolean, default false), setting `machine.bus.strict_fence_i`.

- [ ] **Step 1: Write the failing core tests** in `rust/core/tests/strict_fence_i.rs`.

  Module doc: what strict is and that each case runs on both layouts. A helper generic over `R: Ram` builds `Bus::with_ram(pages, &[0], ram)` with `strict_fence_i` set as asked, writes words with `bus.write(&mut Context::new(h), addr, 3, word)`, and steps a `Hart::new(0)` with `hart.pc` set to the word. Each `#[test]` calls the helper for `TryteRam::default()` and `PackedRam::new(pages)`. Encode instructions as `fetch_after_code_write.rs` does (`isa::encode` for `addi a0, a0, imm`). Use a word in RAM page 2 (`2 * PAGE`) followed by nothing that matters: reset `hart.pc` before each step. Tests and their assertions:

  - `a_strict_hart_keeps_a_word_it_decoded_across_its_own_store`: write `addi a0,a0,1`, step (a0 = 1); store `addi a0,a0,100` over it with hart 0's context; step twice (a0 = 2, then 3: the old word both times); a `fence.i` (write it at another word and step it, or step a `fence.i` placed after the word: builder's choice); step the first word again (a0 = 103).
  - `a_strict_hart_keeps_a_word_it_decoded_across_another_harts_store`: as above with the store from `Context::new(1)`; old word before the fence, new after.
  - `a_strict_hart_reads_a_word_it_never_decoded_new_at_once`: decode word X (counts a mark on its page), store over a different word Y on the same page that the hart never fetched (no code write), and over X (code write); step Y: the new Y, no fence needed.
  - `a_strict_hart_reads_ram_after_its_fence_i`: decode X, store W1 over X, `fence.i`, store W2 over X before fetching it, step X: W2.
  - `without_strict_a_store_over_decoded_code_is_seen_at_once`: the first test with the flag off: the step after the store gives the new word (a0 = 101). Pins today.
  - `bus_fence_i_says_drop_only_under_strict`: `Memory::fence_i` on a `Bus` is false by default and true with the flag; `Memory::strict_fence_i` likewise.

- [ ] **Step 2: Write the failing DMA test** in `rust/core/src/bus.rs` `mod tests`, beside `a_block_read_over_decoded_code_is_a_code_write`.

  `a_strict_hart_keeps_decoded_code_across_a_block_read`: seed the disk's block 0 with a page whose word at the test address is `addi a0,a0,100` (`MemoryDisk::new` then its `write`), set `strict_fence_i`, step a hart over `addi a0,a0,1` at that word on page 3, run the block read into page 3 as `start_read` does, then `bus.code_writes()` is 1 (still counted), the hart's next step runs the old word, and after its `fence.i` the new one. TryteRam only is fine here; the layouts are covered in Step 1.

- [ ] **Step 3: Run them and watch them fail**

  Run: `cargo test -j 2 -p detrytus-core --test strict_fence_i` and `cargo test -j 2 -p detrytus-core --lib a_strict_hart_keeps_decoded_code_across_a_block_read`
  Expected: compile errors on `strict_fence_i` (no field, no method). Then, with only the field and trait method stubbed in (`fence_i` still false, `fetch_miss` unchanged), the strict tests FAIL on the old-word assertions and `without_strict_...` PASSES. Record both runs in the report.

- [ ] **Step 4: Implement**

  Add the field, the trait method and the `Bus` overrides as in Interfaces. In `fetch_miss`'s `code.writes != writes` branch, clear only when `!bus.strict_fence_i()`; adopt the count and take the Acquire fence in both cases. Extend the branch's comment by one or two lines: under strict the hart keeps what it decoded until its `fence.i` (spec, isa.md 7.12). Do not touch the hot `fetch`.

- [ ] **Step 5: Run the core tests**

  Run: `cargo test -j 2 -p detrytus-core`
  Expected: PASS, new tests included.

- [ ] **Step 6: The conformance key and case**

  Add `strict_fence_i` to the key list, the case struct, its parse (a boolean; a non-boolean is an error naming the key, as other boolean keys do), and set `machine.bus.strict_fence_i` beside `latency`. README key table row: "`strict_fence_i` | `true` keeps each hart's decoded code until its own `fence.i`, as `run --strict-fence-i`; default false". New case in `conformance/cpu/memory.toml`, named "under strict fence.i a store to code already run is seen only after fence.i": the existing case's shape, with `strict_fence_i = true`: copy `addi a0, r0, 1` to page 1 and run it; store `addi a0, r0, 20` over it and run it with no `fence.i` (still 1); `fence.i` and run it (20). `expect.exit_code = 1 + 1 + 20 = 22` (sum the three results into `a0`). Watch it fail first with the key parsed but not applied (exit code 41).

  Run: `cargo test -j 2 -p detrytus-conformance`
  Expected: PASS, both layouts.

- [ ] **Step 7: Clippy and format**

  Run: `cargo fmt --all --check` and `cargo clippy -j 2 --workspace --all-targets -- -D warnings`
  Expected: both exit 0.

- [ ] **Step 8: Commit**

```bash
git add rust/core rust/conformance conformance
git commit -m "core: strict fence.i, a hart keeps its decoded code until it fences"
```

### Task 2: `run --strict-fence-i`, and the docs

**Files:**
- Modify: `rust/cli/src/main.rs` (usage text about line 50; `RunArgs` about line 98; its defaults about line 210; the match about line 225; refusals after line 266; `threads_refusals` about line 302; set on the bus at line 522)
- Create: `rust/cli/tests/golden/programs/strict-fence-i.s`
- Modify: `rust/cli/tests/golden/run.toml` (new cases; every usage transcript, regenerated)
- Modify: `docs/platform.md` (mode table row "Code another hart wrote", line 328; "Code written at run time", line 566; Options, after the `--device-latency` paragraph at line 724)
- Modify: `docs/isa.md` (7.12, the `fence.i` paragraph's last sentence)
- Modify: `README.md` (run options table, about line 251)
- Modify: `CONTEXT.md` (a new entry at the end)

**Interfaces:**
- Consumes: `Bus<R>::strict_fence_i: bool` (Task 1).
- Produces: `RunArgs::strict_fence_i: bool`, flag `--strict-fence-i`.

- [ ] **Step 1: Write the program** `rust/cli/tests/golden/programs/strict-fence-i.s`, in the style of `hart-store.s` (header comment saying what it shows).

  Hart 0 copies `addi a0, r0, 1` and a return into RAM page 1, calls it (a0 = 1, keep it in s1), starts hart 1, and spins on a flag word. Hart 1 stores `addi a0, r0, 20` over the copied word, then sets the flag. Hart 0 calls the word again without a fence (add to s1), runs `fence.i`, calls it again (add), and powers off with s1 as the exit code. Under strict: 1 + 1 + 20 = 22. Without: 1 + 20 + 20 = 41.

- [ ] **Step 2: Write the failing golden cases** in `run.toml`:

  - `strict fence.i keeps another hart's store unseen until the fence`: `["run", "--harts", "2", "--no-jit", "--strict-fence-i", "{here}/programs/strict-fence-i.s"]`, status 22, empty stdout and stderr.
  - `without strict fence.i a store by another hart is seen at once`: the same without `--strict-fence-i` and without `--no-jit`; status 41.
  - `strict fence.i needs no-jit`: `["run", "--strict-fence-i", "{root}/examples/hello.s"]`, status 2, stderr the usage text then `detrytus: pass --no-jit with --strict-fence-i: the JIT's lookaside is shared by all harts`.
  - `threads refuses strict fence.i`: `["run", "--threads", "--no-jit", "--strict-fence-i", "{root}/examples/hello.s"]`, status 2, usage then `detrytus: --threads takes no --strict-fence-i: the host's schedule decides when a stale word shows`.
  - `strict fence.i takes a profile`: `["run", "--strict-fence-i", "--profile", "{tmp}/p", "{root}/examples/hello.s"]`, status 0, hello's stdout.

  Run: `cargo test -j 2 -p detrytus-cli --test golden`
  Expected: FAIL ("unknown option --strict-fence-i") on the new cases; the default-mode case PASSES (41).

- [ ] **Step 3: Implement**

  Parse `--strict-fence-i` into `run.strict_fence_i`. In `threads_refusals`, a branch for it with the message above (after the existing ones). After `run.no_jit |= run.profile.is_some()` and the threads check, refuse `strict_fence_i && !no_jit` with the JIT message. Set `machine.bus.strict_fence_i = args.strict_fence_i` beside `latency` (line 522); the threads path never reaches it. Add `[--strict-fence-i]` to the `run` usage line next to `--no-jit`, wrapping as the text does.

- [ ] **Step 4: Regenerate the usage transcripts and check the diff**

  Run: `DETRYTUS_UPDATE_GOLDEN=1 cargo test -j 2 -p detrytus-cli --test golden`, then `git diff --stat rust/cli/tests/golden`
  Expected: the only changes are the usage line in existing cases and the new cases' recorded output, which must match Step 2 exactly. Then `cargo test -j 2 --workspace` exits 0.

- [ ] **Step 5: Docs**

  - platform.md Options, after `--device-latency`: a paragraph on `run --strict-fence-i`: rounds mode only, needs `--no-jit`; a hart keeps every word it decoded until its own `fence.i` or the decode cache's cap, whoever wrote over it (itself, another hart, a device); a word it never decoded is read from RAM; staleness survives remapping and `fence.vm`, as a physically indexed cache's would; for testing a kernel's `fence.i` (trylobite#278); `debug` does not take it.
  - Mode table row "Code another hart wrote": add "(under `--strict-fence-i`, only after `fence.i`, for any writer)" to the rounds cell.
  - "Code written at run time": one paragraph saying what the strict run makes deterministic and pointing at Options.
  - isa.md 7.12: the `fence.i` paragraph's last sentence names `run --strict-fence-i` as the way to see the contract enforced.
  - README run options table: a row for `--strict-fence-i`.
  - CONTEXT.md: an entry (date 2026-12-23): what it is, why the JIT is refused (shared lookaside) and why `--threads` is (no deterministic test), the deferred one-JIT-per-hart option, for trylobite#278.

- [ ] **Step 6: Clippy and format**

  Run: `cargo fmt --all --check` and `cargo clippy -j 2 --workspace --all-targets -- -D warnings`
  Expected: both exit 0.

- [ ] **Step 7: Commit**

```bash
git add rust/cli docs README.md CONTEXT.md
git commit -m "cli: run --strict-fence-i, for testing a kernel's fence.i (trylobite#278)"
```

### Task 3: Measure (controller, after the final review)

- [ ] Build detrytus at the merge base (`183b8ea`) and at the branch head into scratch with `cargo install --root`, never `~/.cargo`.
- [ ] trylobite `make benchmark` in rounds mode with each, matched builds (trylobite at its current pin's tree, `env -u CARGO_TARGET_DIR`, `TRYFS_TIME=1767225600`): identical step counts, host instructions within noise (`/usr/bin/time -l`, medians of 3).
- [ ] Add the figures to the CONTEXT.md entry, commit "docs: measure strict fence.i's default cost".
