# Tryst stage 4, part 1: what the kernel needs of the compiler

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tryst reads CSRs, promises its raw pointer accesses, turns a dense `match` into a jump table, and handles a `Copy` struct of one word as that word.

**Architecture:** Most of the back end stands: it already knows `csrr`, and never reuses, drops or reorders a load through a pointer. A jump table is one new back-end line with many targets, which most passes follow through `effects`; `tidy` and `inline` must also know the label it defines. A one-word struct is a type whose `width` is 1. Passing, results, captures and the borrow rules already ask `width`, `words`, `by_address` or `kept`; these four gain the checked program as an argument, since the rule reads fields and derives, and so do all their callers. The rest of the work is in the places that assume a struct has an address, or a register value no fields.

**Tech Stack:** Rust (workspace edition, no new dependencies), the crates `detrytus-tryst`, `detrytus-tc`, `detrytus-asm`.

**Spec:** `docs/superpowers/specs/2026-12-24-tryst-stage-4-design.md` (binding, with the amendment this plan's pull request makes to it), and `docs/tryst.md` 0.6 (binding for the language).

## For the owner to decide

Approving this plan accepts these. Each settles something the design left open and visible to users.

1. **The servers gain nothing from jump tables yet.** The design said their dispatch would. It does not: each picks its operation with a chain of `if op == ...` (23 in fsd), and no server has a `match` on five or more constants. The design is corrected. Turning those chains into a `match` is trylobite work, wanted or not on its own merits, and not in this plan.
2. **A table is used when the chain would make at least 8 tests** **and the span is at most three words a test.** Each constant counts one and each range two, those joined by `|` separately; `_` or a name counts none. The span is every number from the lowest named to the highest, a table word each. The source then bounds the table's size, and a wide range alone never makes one. Both numbers are starting points; Task 3 measures them and the pull request gives the result.
3. **The one-word rule takes `Word` and raw pointers only**, as the design has it. A struct of one `Tryte`, `bool` or `Float` stays in memory.
4. **The number of a struct's fields shows in what its callers may write**, a private field's too. `see(p, change(inout p))` is refused today and accepted for a one-word struct, as for a `Word`, so a library that later adds a second field can break such a caller. Generic code is held to the stricter rule. The alternative is to refuse it for these types too, which keeps today's rule and costs one more exception in the borrow rules. This plan accepts it.
5. **One kind of `unsafe` code breaks silently.** A `from self` function that builds its view with `builtin::slice(builtin::addr(self.at), 1)` on a one-word struct works today, and would read a dead frame. trylobite is searched for it before the change is made.

## Global Constraints

- Where `docs/tryst.md` and this plan disagree, `docs/tryst.md` wins once Task 1 has changed it.
- The compiler depends on `detrytus-tc` and `detrytus-asm` only.
- Errors are `file:line: message`, one per run, in plain words that name the fix. No input panics the compiler.
- **A program that uses none of this compiles to the same assembly, byte for byte**: no `csrr`, no `match` that takes a table, no `Copy` struct of one word. `detrytus tc` and `detrytus ll` give the same output for every input.
- One concern per file. `check.rs`, `lower.rs` and `alloc.rs` take calls into new files where a body is more than a few lines.
- Each new test is watched failing once. A test that a feature is used reads the assembly; "it ran" is not a test of it.
- `docs/abi.md` changes are a version bump with a CONTEXT.md entry.
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` each run as their own command and are judged by exit status, never through a pipe. Emulator runs are bounded: `perl -e 'alarm N; exec @ARGV' -- detrytus run ...`.
- No em-dashes and no double hyphens in prose. Text in the repository does not cite this plan's tasks. `docs/tryst.md` stays under 72 columns.
- Commits end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Agents never merge and never force-push.

## Language decisions (written into the documents by Task 1)

| Question | Decision |
|---|---|
| `builtin::csrr(N) -> Word` | `N` a constant. `unsafe`. A number that names no CSR is refused, saying so |
| Two `csrr`s | Never merged, moved past each other or a memory access, or dropped, though the result is unused |
| `*p` on a raw pointer | A read or write of a primitive of a word or less is one load or store, in program order, used or not. A `DWord`, struct or array is several. The same for `*p` on a one-word struct as on its word |
| Which `match` takes a table | A subject of type `Word` or `Tryte`; arms of constants, `|` of them, ranges, `_` or a name; the numbers above. Nothing in the language shows which was used, and `docs/tryst.md` gives no numbers |
| Order of arms | The first arm that matches, as today, for a value two arms name |
| A one-word struct | A struct that is `Copy`, with exactly one field, of type `Word`, a raw pointer or a one-word struct, after its type arguments are filled in. Not an enum, a tuple, an array or a closure |
| Where it is that word | Arguments (`let` and `sink`), results, locals, closures' parameters, `extern fn`s on both sides. In memory (a field, an element, an enum's payload, a static) its layout is as it was: a word |
| Other languages | Have no such type. abi.md says that Tryst passes and returns one as a word, and that the other side of an `extern fn` declares a word; `tc` and `ll` do not change |
| `inout` | Still an address |
| `builtin::addr` of a `let` parameter of one | The address of the callee's own copy, good until it returns, as for a `Word`. So a `from` view made of it with `builtin::slice` no longer outlives the call |

## Who makes it, and who judges it

| Made | Judged | One definition |
|---|---|---|
| "this type is one word" | the caller, the callee, results, captures, the borrow rules, `addressed` | one function beside `types::is_copy`, asked by `width` |
| "this is a CSR" | the assembler, the compiler | `isa::csr_name`, reached through `detrytus-asm` |
| a table's entries | the back end's flow, trylobite's stack check | the labels on the table's line; the `.word`s directly after its `jalr` |
| the table's label | `tidy`, `inline`, the `la` before it | the `jtab` line |
| "these arms are dense" | the lowering | one function in `lower/matching.rs` |

## Review Focus

Each states the expected result and where it is tested.

- **`width` is asked of generic types by the borrow rules**, through `kept`, where a field's type may be a parameter. Expected: a type whose field is `T` is kept, as `T` itself is, and nothing panics. (Task 4)
- **What the borrow rules now allow.** A one-word struct is copied when it is read, so `see(p, change(inout p))` is accepted, and must see the old value. Rule and lowering ask the same function, so neither can move alone. (Task 4)
- **`inout` patterns on a one-word struct lose their write.** With the rule in and nothing else, `match p { P { at } => { at += 1; } }` on an `inout` parameter compiled and changed nothing. `binds_exclusive` says no to every struct pattern, and `test`, `bind`, `matches_value` and `test_at` take a register value to have no fields. Expected: `match`, `if let` and `for inout` write through, on a parameter, a field of a larger struct, a slice's element and a nested one. (Task 4)
- **A local in a register has no address.** `addressed` counts an `inout` argument only where the local itself is named, since a struct always had an address. The fix is to take the root of the place always, for a receiver too. Expected: `f(inout p.at)`, `p.at.m()` with an `inout self`, `inout` patterns on `p`, and a closure that borrows `p` or `p.at` each give `p` a home in memory. (Task 4)
- **Code that takes a struct's memory** (`memory`, `match_memory`, derived comparisons, copies, literals, `?` and `Option` payloads) meets one with no memory. Expected: a test for each. (Task 4)
- **`UnsafeCell` and `AtomicWord` hold one word and must keep their address.** They are not `Copy`. Expected: a test that their code is unchanged. (Task 4)
- **A table inside a function that is copied into its caller**: its labels are renamed, and the table's own label with them. `inline` finds a body's labels by their `:`, and the table's is only an operand, so a copy of a copy defined it twice. (Task 2)
- **A `match` whose arms are all empty.** `tidy` drops a jump whose targets are all the next label, which would take the table and leave the `la` that names it. (Task 2)
- **A label only a table names** is neither removed as unused nor missed when a jump to a jump is shortened, and an arm that only panics may go after the return. (Task 2)
- **Ranges as wide as a `Word`.** `match x { -3812798742493..=0 => 1, 1..=3812798742493 => 2 }` is legal, and a rule that counted the values in a range asked for a table of all of them. Expected: a chain. (Task 3)
- **Arms of a `match inout`**, whose names write through, and arms with drops, behave as in the chain. (Task 3)

---

One branch, one pull request. Each task ends with the workspace's three checks green.

### Task 1: The documents, `csrr` and the pointer promise

**Files:** Modify `docs/tryst.md` (0.7: sections 5, 6, 7, 9, 22, 30), `docs/abi.md` (0.6: 2.2, 2.3, 2.6), `CONTEXT.md`, `rust/tryst/src/{resolve,check}.rs`, `rust/tryst/src/lower/call.rs`, `rust/asm/src/lib.rs` (a way through to `csr_name`); Create `rust/tryst/tests/machine.rs`; Modify `AGENTS.md` (the test's line).

- [ ] **Step 1:** Compile every golden, and trylobite's Tryst trees, with the compiler before any change, and keep the output outside the repository.
- [ ] **Step 2:** Write the tables above into the documents.
- [ ] **Step 3: Failing tests:** `csrr_reads_a_csr` (`cycle` twice, the second larger; `hartid` is 0), `csrr_needs_unsafe`, `csrr_takes_a_constant`, `a_number_that_is_no_csr_is_refused`, `reads_are_neither_merged_nor_dropped` (two of one CSR, and one whose result is unused, counted in the assembly).
- [ ] **Step 4: Tests of the promise,** which pass today and are each watched failing by breaking the pass they guard, then restoring it: two reads through one pointer; a read not used; two writes of one value; a read after a write of the same place; a loop that polls; each of them in a function copied into its caller. All count `lw` and `sw` in the assembly.
- [ ] **Step 5: Run** `cargo test -p detrytus-tryst --test machine`: FAIL for Step 3's. **Step 6: Implement;** the CSR is written by its number, as `ll` does, since a name could be taken for a function's. **Step 7: Run**: PASS.
- [ ] **Step 8: Commit** `docs: tryst.md 0.7 and abi.md 0.6` and `feat: tryst reads CSRs`.

### Task 2: A jump table in the back end

**Files:** Modify `rust/tc/src/alloc.rs` (`effects`, `render`, `tidy`, `inline`, the cost of a copy), its tests.

**Interfaces:** the line `jtab %r, TABLE, L0, L1, ...`: control goes to the address in `%r`, one of the `L`s, and never on. It prints as `jalr zero, 0(r)`, then `TABLE:` and its `.word`s, always directly after. Loading the address is ordinary lines before it.

- [ ] **Step 1: Failing tests:** a value live into one arm only keeps its register; a label only the table names stays; a jump to a jump is shortened in the table too; code after the line is dropped as unreachable; a panic-only arm goes after the return; every entry the label that follows, which keeps its table; copied twice into one caller, and through a second function that is itself copied and also stands alone: each label is defined once and the program runs; a table's entries count towards the cost `inline_candidate` gives; a table of 100 labels.
- [ ] **Step 2: Run** `cargo test -p detrytus-tc`: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS, with every golden unchanged.
- [ ] **Step 5: Commit** `feat: the back end has jump tables`.

### Task 3: A dense `match` uses one

**Files:** Modify `rust/tryst/src/lower/matching.rs`; Create `rust/tryst/tests/jump_tables.rs`.

- [ ] **Step 1: Failing tests:** `seventy_arms_take_one_jump` (the assembly has one `jalr zero` and no chain; with arms of equal bodies, the first and the last take equal steps); `every_value_finds_its_arm`: a family generated from a fixed seed (values, ranges, `|`, overlaps, gaps, negative values, with and without a name in the last arm), each compiled as a `match` and as `if`s and compared at every value of the span and two past each end; the two ends of `Word` and of `Tryte`; `match inout`; an arm with a drop; a `match` inside an arm; `a_sparse_match_keeps_its_chain`; `seven_values_keep_their_chain`; `a_wide_range_keeps_its_chain` (eight constants and `100..=100000`) and `ranges_over_all_of_word_keep_their_chain` (eight constants, and ranges that cover the rest of `Word`), where only the span refuses a table; `empty_arms_assemble`; `a_small_function_with_a_large_table_is_not_copied`, called from two places, since one with a single call always is.
- [ ] **Step 2: Run:** FAIL. **Step 3: Implement:** one function says whether the arms are dense, and each value's arm is found with `matches_value`, as for a `Trit`. **Step 4: Run**: PASS.
- [ ] **Step 5: Measure** steps and trytes, table against chain, at 4, 8, 16 and 70 arms, uniform values. Set the two numbers from it, and write it in CONTEXT.md.
- [ ] **Step 6:** Compare with Task 1's output: byte-identical but for a `match` that takes a table, each named in the report. Keep this output for Task 4.
- [ ] **Step 7: Commit** `feat: a dense match is a jump table`.

### Task 4: One-word structs in registers

**Files:** Modify `rust/tryst/src/types.rs` (the rule), `rust/tryst/src/lower.rs` (`width`, `words`, `by_address`, `kept`, `addressed`), `lower/{place,matching,aggregate,compare,call,closure,expr,memory,drop}.rs`, `flow/lower.rs`, `flow/lower/keep.rs`; Create `rust/tryst/tests/one_word.rs`; Modify `rust/tryst/tests/borrows.rs`.

- [ ] **Step 1:** Read trylobite's 60 lines with `builtin::addr` (main at `8edff09`) for one that takes a `let` parameter of such a type, above all one that builds a `from` view. Its `U32`, in `tryst/octets`, and `Ring` and `Frame`, in ipd, are such types. One that breaks is reported and goes to the owner before the change is made.
- [ ] **Step 2: Failing tests.** The crate's tests today pass with the rule in and the `inout` patterns broken, so they show nothing here. In the assembly: `a_method_on_one_has_no_frame_and_no_load`, `it_returns_in_a0`, `an_extern_fn_takes_it_in_a_register`, `a_nested_one_too`, `a_generic_one_at_word` and `not_at_tryte`. Run and compared with the same program on a bare `Word`: fields read, assigned and `+=`; every shape in Review Focus; in a struct, an array, a static, an `Option` through `?` and `match`, a closure's capture by copy and by borrow; as the seventh argument, on the stack; derived `Eq` and `Ord`; through a generic function and a trait method; `builtin::addr` of a local, written through and read back. Unchanged: `UnsafeCell`, `AtomicWord`, a struct that is not `Copy`, one with two fields.
- [ ] **Step 3: Run:** FAIL. **Step 4: Implement**, the rule first, then each place the tests stop at. **Step 5: Run**: PASS.
- [ ] **Step 6:** Compare with Task 3's output. Expected: byte-identical but for a type the rule covers; each difference is named in the task's report.
- [ ] **Step 7:** ipd before and after: its test image passes, with its steps and its size in the report. A prototype ran it in fewer steps (576,531 against 635,710) and made it larger (270,679 bytes against 248,201): the growth is explained, and removed if it is the compiler's doing.
- [ ] **Step 8: Commit** `feat: a Copy struct of one word is that word`.

### Task 5: The kernel trial again, and the pull request

- [ ] **Step 1:** In a scratch copy of trylobite: `rk_pick` and `rk_requeue` in Tryst with `Proc` as a struct and the real `csrr`, against today's kernel. `tools/benchmark.py`, one hart. Expected: at least the 2.7% that the bare `Word` gave. A shortfall is explained before going on. ipd is measured too, with the benchmarks its port used.
- [ ] **Step 2:** In the same copy, a 70-arm `match` on the system call numbers: steps for the first call and the last beside the Rust table's.
- [ ] **Step 3:** trylobite's servers and programs built with this compiler, and its full suite run on them.
- [ ] **Step 4:** The three checks, each its own command. The over-engineering review, and a fresh reviewer on the whole diff, first of all on what the borrow rules now accept; each finding comes with a test that fails before its fix, and the fixes get a review of their own.
- [ ] **Step 5:** Open the pull request, "Tryst stage 4, part 1: what the kernel needs", with the figures from Tasks 3 and 5, and stop for the owner's merge.

What trylobite's `tools/server.py` must learn (a `jalr zero` whose next lines are a table of the function's own labels is a jump, not a call through a pointer) goes in with the new version there, in part 2.
