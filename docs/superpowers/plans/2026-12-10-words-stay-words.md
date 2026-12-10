# An `i64` that fits a word stays a word (#112, steps 1 and 2)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In the Rust translator (`rust/tc`, `detrytus ll`), an `i64` value known to fit a word is held as one word register instead of two 32-bit limbs. Its limbs are made only when an operation needs them (step 1). A compare of two in-word values is one word compare (step 2). This closes #112's "done when" for steps 1 and 2. Steps 3 (loop counters) and 4 (adds, division) become their own issues, each with a figure.

**Why:** #112's measurements (comments 1 and 3 on the issue):
- Limb code is 16.1% of trylobite's steps from boot to the prompt.
- About 8% of boot steps is limb code on values already known to fit a word.
- The `Word` migration (trylobite #220) doubled fsd's joins in 1,000 random lookups (451,535 to 905,441 steps).

Every crate migrated through trylobite #221 to #224 adds more.

**Architecture:**
- **Analysis.** A per-function analysis marks each `i64` SSA value that provably fits a word: Task 1.
- **Representation.** The lowering binds such a value to a new `V::Word(reg)`, one register holding its value. `leaves_of` makes limbs from it on demand, once per block, through the existing `split_word`, whose `split_from` record keeps `join_word` free. `join_word` of a `V::Word` is the register itself. Phis and selects of in-word values carry one register: Task 2.
- **Compares.** `icmp` (and a compare fused into a branch) on two in-word operands emits one word compare or compare-and-branch: Task 3.

Nothing else changes: arithmetic on `i64`, calls, returns, loads and stores of `i64` memory all still use limbs, made lazily from the word when needed.

**Tech Stack:** Rust, the `rust/tc` crate. Tests: `rust/tc/tests/ll.rs` (`run`, `run_text`, `translate_text`, `function_asm`), `rust/tc/tests/wide_lib.rs`, and the rest of the workspace.

**Spec:** issue #112 and its three comments; docs/rust.md ("64-bit integers", "Words and the machine"); detrytus CONTEXT.md entries for #109, #110 and #111.

## Global Constraints

- **Identical results.** Every translated program computes exactly what it computed before, for every input. A value marked "fits a word" must provably be within ±(3²⁷ − 1)/2 on every path. If in doubt, it is not marked.
- **Sources of "fits a word" (exhaustive; anything else is not marked):**
  1. the result of a word builtin that returns a word: `detrytus.lw`, `csrr`, `tex`, `tins`, and the #110 word builtins `wadd`, `wsub`, `wmul`, `wmulh`, `wdiv`, `wrem`, `wmin`, `wmax`, `tmin`, `tmax`, `wsh`;
  2. `sext` or `zext` of an integer of 32 bits or fewer to `i64`;
  3. an `i64` constant within the word range;
  4. a `phi`, `select` or `freeze` whose every incoming or operand value is marked. This needs an optimistic fixed point over the function, because phis can be cyclic.
- **Not sources:**
  - any `i64` arithmetic (`add`, `sub`, `mul`, `shl`, ...), which can leave a word;
  - a load of an `i64` from memory (8 trytes, binary limbs);
  - a call's result or a function's parameter (the ABI passes two words);
  - `trunc` results, `inttoptr`/`ptrtoint`, `bitcast`;
  - `wcmp` (it returns an `i32`, already one register).
- **The ABI does not change.** A `V::Word` passed to a call, returned, or stored to memory is split into limbs there, exactly as an `i64` is today.
- **Repository rules.** detrytus CI's gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (whole workspace). No em-dashes or double hyphens in prose; comments explain why. A CONTEXT.md entry and docs/rust.md updates. Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never force-push.

## Review Focus

1. **A value that leaves the word range is never treated as fitting.** `mul` or `shl` of two in-word values, `add` of `WORD_MAX` and 1, an `i64` loaded from memory, a call result, and a phi with one wide incoming value must all stay limbs. Tests check each one translates to limb code and gives the host's answer. (Tasks 1 and 2.)
2. **Phi cycles.** In a loop whose counter is a phi of a constant and an `add` of the counter, the counter is not marked, because `add` is not a source. In a loop whose phi takes a builtin result each turn, it is marked. The fixed point must converge, and must not mark a value through a cycle that includes an unmarked edge. (Task 1.)
3. **Lazy limbs, once per block.** A `V::Word` used twice for its limbs in one block splits once. Used in two blocks, it splits in each, or once in a dominating block if the implementer chooses that and argues soundness. Splits never happen where nothing needs them: `lw` then `sw` of the same value emits no `band`/`bsh`. (Task 2.)
4. **Compares at the word edges.** `icmp slt/sgt/sle/sge/eq/ne` of in-word operands, and `ult/ugt/ule/uge` (unsigned on a value that may be negative: the word compare must reproduce `i64`'s unsigned order, or unsigned predicates stay on limbs), at `±WORD_MAX`, 0 and ±1, all give the host's answers. A fused compare-and-branch on in-word operands is one instruction plus the branch. (Task 3.)
5. **Nothing regresses for wide values.** `wide_lib.rs` (the 64- and 128-bit helpers) and every existing translation test pass unchanged. Size and steps for code with no in-word values are unchanged. (Task 4.)

---

### Task 1: the "fits a word" analysis

**Files:** a new module `rust/tc/src/ll/lower/word.rs` (or a section of lower.rs; the implementer's choice, stated in the report), called once per function before lowering. Its tests go in the module or in `rust/tc/tests/ll.rs`.

**Interfaces produced:** `fn in_word(func: &Function, module: &Module) -> HashSet<String>`, the names of `i64` SSA values that fit a word. The exact signature fits lower.rs's types. It is used only by the lowering.

- [ ] **Step 1: Write the failing tests** on IR text (through the module directly, or `translate_text` plus a debug hook the module exposes for tests):
  - **Marked:** `lw`'s result; `sext i32` to `i64`; `zext i16` to `i64`; constant 5; constant `WORD_MAX`; a phi of two builtin results; a select of a builtin result and a constant; `freeze` of a builtin result; a loop phi whose back edge is a builtin result.
  - **Not marked:**
    - constant `WORD_MAX + 1`;
    - `add` of two marked values;
    - `mul`, `shl`;
    - `load i64`;
    - a call result, a parameter;
    - a phi with one unmarked incoming value;
    - a loop counter phi whose back edge is an `add` (Review Focus 2).
- [ ] **Step 2: Implement** as an optimistic fixed point: start with every phi, select and freeze marked, then unmark until stable. Only the listed sources seed it.
- [ ] **Step 3: Run the tests.** They pass. `cargo test -p detrytus-tc` passes too; the analysis is not used yet.
- [ ] **Step 4: Commit:** `tc: which i64 values fit a word, per function (#112)`.

### Task 2: in-word values held as one word (step 1)

**Files:** `rust/tc/src/ll/lower.rs`:
- `enum V` gains `Word(&'static str)`;
- the bindings of marked values;
- `leaves_of` (lazy split);
- `join_word` (a `V::Word` is its register);
- phis and selects of marked values;
- `store_scalar`/calls/returns, which split where they need limbs;
- `label()`'s comment about `split_from`.

docs/rust.md ("64-bit integers": in-word values stay one word) and CONTEXT.md.

- [ ] **Step 1: Write the failing tests** in `rust/tc/tests/ll.rs`:
  - `lw` then `sw` of the same `i64`: no `band`/`bsh` in the function (`function_asm`).
  - A builtin result passed through a phi from two blocks into another builtin: no split and no join.
  - A marked value used by `add` (an `i64` op): it splits once and gives the host's answer.
  - The same value split in two blocks gives the right answer.
  - Each Review Focus 1 case gives the host's answer.

  The red tests are the two shape tests; the answer tests pin behaviour and may pass today.
- [ ] **Step 2: Implement.** A marked value is bound to `V::Word`. `leaves_of` on a `V::Word` calls `split_word` (which records `split_from`) and caches the limbs for the rest of the block. Phi copies of a marked phi move one register.
- [ ] **Step 3: Run the tests.** `rust/tc` passes, and so does the whole workspace with clippy and fmt.
- [ ] **Step 4: Commit:** `tc: an i64 that fits a word stays one word until its limbs are needed (#112)`.

### Task 3: in-word compares (step 2)

**Files:** `rust/tc/src/ll/lower.rs`: `icmp` lowering, and the fused compare-and-branch (`fused`), for two `V::Word` operands (or one `V::Word` and an in-range constant). Tests, docs/rust.md, CONTEXT.md.

- [ ] **Step 1: Write the failing tests:**
  - shape: `icmp slt` of two in-word values fused into a branch is one compare-and-branch (`blt` or similar), with no limb sequence;
  - every predicate at the edges gives the host's answer (Review Focus 4).

  For unsigned predicates on values that may be negative, either derive the unsigned order correctly, for example by biasing or by comparing sign first, or leave them on limbs and say so.
- [ ] **Step 2: Implement.**
- [ ] **Step 3: Run the tests,** then the workspace gates.
- [ ] **Step 4: Commit:** `tc: a compare of two in-word i64 values is one word compare (#112)`.

### Task 4: measure, docs, and the follow-ups

- [ ] **Step 1: Measure trylobite** with #112's method (the tagging scripts in its second comment, applied to a scratch copy; boot to the prompt, `--trace --no-jit`), on trylobite main pinned to detrytus main, then built with this branch. Report:
  - boot steps before and after;
  - limb-code steps before and after;
  - fsd's 1,000-lookup join/split counts before and after (comment 3's table);
  - `make benchmark` before and after;
  - kernel and fsd image sizes.

  Use matched builds: `detrytus run shell.s` assembles the kernel and servers from the tree at run time, so build, then run, per detrytus version.
- [ ] **Step 2: Post the figures on #112.** Open issues for step 3 (loop counters, with the bound check) and step 4 (adds, division), each carrying its figure from the tagging. File them only with the owner's go-ahead, or list them in the PR body for the owner.
- [ ] **Step 3: Final gates and commit.** CONTEXT.md entry: the analysis's sources, why arithmetic is not a source, the lazy split, the compare rule, and the figures.
