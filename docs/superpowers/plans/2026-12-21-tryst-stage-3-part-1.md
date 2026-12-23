# Tryst stage 3, part 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tryst gains closures, iteration with borrows passed down, crates and a server-section output, and trylobite's file server fsd runs as Tryst on the Tryst tryfs, passing the guest's file tests.

**Architecture:** The compiler (`rust/tryst/`) gets closures as anonymous structs of their captures, monomorphised through compiler-known `Fn`/`FnMut`/`FnOnce` bounds; borrow-holding types are inferred, as `Sync` is; `for` binds slice elements as borrows; a crate is a second module tree named on the command line, its symbols prefixed with its name. A new output mode emits assembly with a symbol prefix and no start code, which trylobite's `fsd.s` includes in place of the Rust's translation.

**Tech Stack:** Rust 2024 in the detrytus workspace (`detrytus-tryst` on `detrytus-tc`'s back end); Tryst `.tst` and the Makefile, `tools/server.py` and CI in trylobite.

**Spec:** `docs/superpowers/specs/2026-12-21-tryst-stage-3-design.md` (binding; part 1), on top of `docs/tryst.md` 0.4, the stage 2 design and the language design `2026-12-13-native-language-design.md`.

## Global Constraints

- Stage 2's constraints hold: crate deps `detrytus-tc` and `detrytus-asm` only; errors `file:line: message`; refused programs exit `BAD_INPUT`; what is not built yet is refused by name through `error::not_yet` ("WHAT is not supported yet (WHEN)"); goldens for CLI output; one concern per file; each test watched failing once.
- No binary in the language: no binary integer type, no binary operators, no `usize`. No reference type: a borrow is a slice or a parameter, passed down, never handed back except by a `from` projection.
- Closures are written `fn(x) x + 1` and `fn(x) { .. }`; `|` keeps one meaning (tritwise union). Function pointer types stay refused ("no stage planned").
- Borrow-holding types are inferred, never written: a struct, enum, tuple or closure holding a slice or a borrow-holding value is borrow-holding; it lives in a local until the end of its block, and never in a field of a type that is not itself borrow-holding, a collection, an escaping closure, or a return other than a `from` projection.
- ABI `docs/abi.md` 0.3; a closure's layout and how `Fn` calls lower go into it, with a version bump and a CONTEXT entry, if they change anything it states.
- detrytus: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` pass after every task, each its own command, judged by exit status; every cargo or test run bounded in wall time (`perl -e 'alarm N; exec @ARGV' --`, no `timeout` on this Mac).
- trylobite: its Rust crates do not change; the fsd port lands after the detrytus PR is merged by the owner and `detrytus.rev` moves to it, in a commit of its own.
- Disk format, the file protocol (`FS_PROTOCOL`), mode bits and the process ABI do not change.
- Prose: no em-dashes or double hyphens, in docs, comments and commit messages; tracked text does not cite plan tasks, rulings or reports. Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Agents never merge and never force-push; a branch behind its base gets the base merged in.

### Part 1 language decisions (coordinator's calls, written into `docs/tryst.md` 0.5 by Task 1)

- **Closure expression:** `fn(a, b: Word) expr` or `fn(a) { stmts }`; parameters take modes as function parameters do (`inout a`), types optional, inferred from the bound the closure meets. A closure's type is anonymous and unnamable.
- **Fn traits:** `Fn(A, B) -> R`, `FnMut(..)`, `FnOnce(..)` in bounds only (`F: Fn(Word) -> bool`, `where F: FnMut(inout Word)`). A closure that changes a capture is `FnMut`; one that moves a capture out is `FnOnce`; `Fn` implies `FnMut` implies `FnOnce`. A call `f(x)` on a value of a type with such a bound. A named function or a method path (`Self::named`) meets any bound its signature fits.
- **Capture:** by the closure's use of each name: a read is a `let` borrow, a change an `inout` borrow, a move a move. A closure that escapes (stored in a field, a collection, returned, or passed to a `sink` parameter) captures by move only; capturing a borrow there is refused: "a closure that escapes cannot capture `x`, a borrow".
- **`for` over a slice:** `for d in v` binds `d` as a `let` borrow of each element; `for inout d in v` as an `inout` borrow (the slice is then exclusively borrowed for the loop); `for d in v[a..b]` likewise. `for i in a..b` is unchanged.
- **`Iterator`** in the prelude: `trait Iterator { type Item; fn next(inout self) -> Option[Self::Item]; }`; `for x in it` over any iterator by value. Prelude iterators: `Range` (`a..b`), `Copied[T: Copy]` (`v.copied()` over a slice of a `Copy` type), `Indices` (`v.indices()`), and the adapters `map`, `filter`, `enumerate`, `take`, `sum`, `count`, `all`, `any`, `position`, `find`, `max`, `min` as methods with default bodies on `Iterator`.
- **Slice methods taking a closure** (the closure's parameter is a `let` borrow of the element, `inout` for the `_mut` forms): `any`, `all`, `position -> Option[Word]`, `rposition`, `count_where -> Word`, `for_each`, `for_each_mut`.
- **`Option` and `Result` helpers** taking closures: `map`, `and_then`, `is_some_and`, `is_none_or`, `unwrap_or_else`, `ok_or_else`, `map_err`, `filter`.
- **Crates:** `detrytus tryst main.tst --crate tryfs=path/lib.tst` (repeatable); `use tryfs::fs::Fs` and `tryfs::fs::Fs` reach a crate's `pub` items from its root; a crate's own paths start at its root as today; a crate's symbols are prefixed `NAME$`; two crates may define the same name. A crate may itself take `--crate` arguments (the command names every crate once; a crate names the ones it uses with `use`).
- **Server section** (`--section PREFIX`, with `-S`): assembly with no start code, no test runner, every symbol the program defines prefixed `PREFIX$`, `extern fn` and `extern static` names left as written, and `pub fn` items of the root kept even if unused (they are entries). Statics go in the section's data as they do today.

## Review Focus

- **A borrow escaping through a closure or a borrow-holding value:** a closure capturing a local slice stored in a struct field, returned, or pushed into an array of closures; a `Copied` iterator over a local returned from its function. Expected each refused naming the borrow. Tests in Task 4.
- **`for inout` aliasing:** `for inout d in v { v.len(); }` and `for d in v { v[0] = 1; }`; expected exclusivity errors, as for any `inout` borrow. Tests in Task 6.
- **Two crates with the same names:** a program and its crate both defining `fn find`, `struct Node` and a `static` of the same name, all used; expected it links and each call reaches its own. Test in Task 3.
- **FnOnce and FnMut misuse:** an `FnOnce` closure called twice, an `FnMut` closure passed where `Fn` is bound, a closure changing a capture while the captured place is borrowed elsewhere; expected compile errors naming the closure and the trait. Tests in Task 5.
- **fsd's stack:** the Tryst fsd's deepest call chain within `FS_STACK_PAGES` (closures are inlined or monomorphised, so frames may grow); expected `tools/server.py`'s stack check to hold and to fail the build when exceeded. Test in Task 11.

---

## Part 1a: detrytus (one branch, one PR at the end of Task 8)

### Task 1: The language document

**Files:** Modify `docs/tryst.md` (to 0.5: new sections for closures and the `Fn` traits, iteration and borrow-holding types, crates, the server section; the refusals list in section 12 updated), `CONTEXT.md` (entry "Tryst stage 3, part 1: the design in the specification"); no code.

- [ ] **Step 1:** Write the sections from the decisions above, each with an example that Task 8's doc check will compile; keep stage 2's style (tryst.md 13 to 23).
- [ ] **Step 2:** Check prose: no line over 72 columns outside code and tables, no em-dashes or double hyphens.
- [ ] **Step 3: Commit** `docs: tryst.md 0.5, stage 3 part 1's language`.

### Task 2: Syntax

**Files:** Modify `rust/tryst/src/lex.rs`, `parse.rs`, `syntax.rs`; Test `rust/tryst/tests/parse_closures.rs`.

**Interfaces:** Produces `Expr::Closure { params: Vec<Param>, body: Box<Expr>, span }` (a `Param` as a function's, with `ty: Option<Type>`), `Type::FnBound { kind: FnKind /* Fn, FnMut, FnOnce */, params: Vec<(Mode, Type)>, ret: Option<Box<Type>> }` (only in bounds), `Stmt::For { binding, mode: Mode /* Let or Inout */, iter: Expr, body }`.

- [ ] **Step 1: Failing tests:** `a_closure_with_an_expression_body`, `a_closure_with_a_block_body_and_typed_params`, `an_inout_closure_param`, `fn_bounds_in_where_and_inline` (`F: Fn(Word) -> bool`, `where F: FnMut(inout Word)`), `for_inout_parses`, `a_fn_pointer_type_is_still_refused` ("a function pointer is not supported yet (no stage planned)"), `a_fn_bound_outside_a_bound_is_refused`.
- [ ] **Step 2: Run** `perl -e 'alarm 600; exec @ARGV' -- cargo test -p detrytus-tryst --test parse_closures`: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS; whole suite green.
- [ ] **Step 5: Commit** `tryst: stage 3 part 1's syntax`.

### Task 3: Crates

**Files:** Modify `rust/tryst/src/load.rs` (a crate root per `--crate`), `resolve.rs` (crate names as path roots), `lower/mono.rs` (symbol prefix per crate), `error.rs` (drop the crate-import refusal for `use NAME::` of a named crate; keep it for `extern crate` and unnamed ones), `rust/cli/src/tryst.rs` (`--crate NAME=PATH`, repeatable); Test `rust/tryst/tests/crates.rs`, a golden for `--crate` usage errors.

**Interfaces:** Produces `pub fn compile_with(path: &Path, crates: &[(String, PathBuf)], opts: &Options) -> Result<Output, Failure>` in `rust/tryst/src/lib.rs` (`compile` and `compile_tests` call it with none); `Options { tests: bool, section: Option<String> }` (section used by Task 8).

- [ ] **Step 1: Failing tests:** `a_program_uses_a_crates_pub_fn`, `a_crates_private_item_is_refused` ("`x` is private to crate `c`"), `two_crates_define_the_same_names` (Review Focus: `fn find`, `struct Node`, a `static` in both, each reached), `a_crate_uses_a_crate`, `an_unknown_crate_is_refused_by_name`, `generic_code_from_a_crate_is_instanced_in_the_user` (a `max[T]` from the crate used at two types).
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `tryst: crates`.

### Task 4: Borrow-holding types

**Files:** Modify `rust/tryst/src/types.rs` (an inferred `holds_borrow(ty) -> bool`, as `Sync` is found), `check/item.rs` (fields), `flow/lower.rs`, `moves.rs`, `exclusive.rs` (a borrow-holding local keeps its source borrowed until its block ends); Test `rust/tryst/tests/borrow_holding.rs`.

**Interfaces:** Produces `types::holds_borrow(&Ty) -> bool` and the checker rule; the rule's error "`x` holds a borrow of `y`, so it cannot WHERE" (WHERE: be a field of `S`, be returned, go into a collection, be captured by a closure that escapes).

- [ ] **Step 1: Failing tests:** `a_struct_with_a_slice_field_lives_in_a_block`, `it_cannot_be_returned_unless_projected` (with `from`, accepted), `it_cannot_be_a_field_of_a_plain_struct`, `a_borrow_holding_type_argument_makes_the_instance_borrow_holding` (`Option[View]` in a local, then refused as a field), `its_source_stays_borrowed_until_the_block_ends` (a write to the source inside the block refused, after it accepted), and the Review Focus line on escapes (a `Copied`-like iterator returned; stored in a struct field).
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `tryst: borrow-holding types, inferred`.

### Task 5: Closures in the checker

**Files:** Create `rust/tryst/src/check/closure.rs` (closure types, capture analysis, the escape rule, parameter inference from a bound); Modify `check/traits.rs` (compiler-known `Fn`, `FnMut`, `FnOnce`, named functions meeting them), `check/call.rs` (calling a value whose type has an `Fn` bound), `moves.rs`, `exclusive.rs` (captures as borrows for the closure's life); Test `rust/tryst/tests/closures_check.rs`.

**Interfaces:** Produces `Ty::Closure(ClosureId)` (anonymous), `ClosureInfo { captures: Vec<Capture { place, mode: Let | Inout | Move }>, kind: FnKind, sig }`, used by Task 6's lowering.

- [ ] **Step 1: Failing tests:** `a_closure_meets_fn`, `a_changing_closure_is_fnmut_not_fn`, `an_fnonce_closure_called_twice_is_refused`, `an_fnmut_where_fn_is_bound_is_refused`, `a_named_function_meets_a_bound`, `params_are_inferred_from_the_bound`, `an_escaping_closure_cannot_capture_a_borrow` ("a closure that escapes cannot capture `x`, a borrow"), `a_capture_keeps_its_place_borrowed` (a write to an `inout`-captured local while the closure lives, refused), and the Review Focus lines.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `tryst: closures in the checker`.

### Task 6: Closures lowered, and iteration

**Files:** Create `rust/tryst/src/lower/closure.rs` (a closure as a struct of its captures, by value or by address; its body as a function taking that struct; instanced per closure type through `mono`); Modify `lower/mono.rs`, `lower/call.rs`, `lower/expr.rs` (`for` over a slice, `for inout`, `for` over an `Iterator`), `prelude.tst` (`Iterator`, `Range`, `Copied`, `Indices`, the adapters, the slice and `Option`/`Result` methods of the decisions above); `docs/abi.md` if a closure's layout or call is stated there (with its bump); Test `rust/tryst/tests/closures_run.rs`, `rust/tryst/tests/iteration.rs`.

- [ ] **Step 1: Failing tests (run on the bare machine, exit values):** `a_closure_adds_its_capture` (exit 12), `an_fnmut_counter_counts` (exit 3), `a_closure_passed_through_two_generics`, `position_finds_a_struct_by_field` (over `[Dev]`-like non-`Copy` structs, exit the index), `any_and_all_over_structs`, `for_inout_changes_each_element` (sum after, exit 6), `for_over_a_range_and_over_copied_and_indices_agree`, `map_filter_sum_over_copied` (exit 30), `enumerate_and_take`, `option_helpers` (`map`, `and_then`, `is_none_or`, `unwrap_or_else`), `result_map_err`; the Review Focus `for inout` aliasing refusals.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS; all goldens unchanged unless the change is deliberate and reviewed.
- [ ] **Step 5: Commit** `tryst: closures lowered, and iteration`.

### Task 7: The server section

**Files:** Modify `rust/tryst/src/emit.rs` (a section output: no `start.s`, no test runner, root `pub fn`s kept, every defined symbol prefixed), `rust/cli/src/tryst.rs` (`--section PREFIX`, valid only with `-S`); Test `rust/tryst/tests/section.rs`, a golden of `detrytus tryst --section fs -S` on a small program.

- [ ] **Step 1: Failing tests:** `a_section_has_no_start_code_and_prefixes_its_symbols` (no `_start`, `fs$main_like`, `fs$` on statics and instances), `extern_names_are_left_as_written`, `a_root_pub_fn_is_kept_unused`, `a_section_assembles_inside_a_host_program` (a small assembly host that `.include`s the output, sets up `sp`, calls `fs$entry` and exits with its result: exit 7), `section_without_S_is_refused`.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS.
- [ ] **Step 5: Commit** `tryst: a server section output`.

### Task 8: Documentation check, goldens, and the detrytus PR

**Files:** Modify `docs/tryst.md` (match what was built), `CONTEXT.md` (entry "Tryst stage 3, part 1, built": the calls made and their reasons, what is deferred), `AGENTS.md` (the new modules and test files); Test `rust/tryst/tests/doc_examples.rs` (each tryst.md 0.5 example compiled, and run where it has a `main`).

- [ ] **Step 1:** Write `doc_examples.rs` extracting the fenced `tryst` blocks of the new sections; run: FAIL where the doc disagrees; fix the doc or the compiler (a compiler fix gets its own test).
- [ ] **Step 2:** Full checks: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, each its own bounded command.
- [ ] **Step 3: Commit** `docs: Tryst stage 3 part 1, built`. Then push the branch and open the detrytus PR "Tryst stage 3, part 1: closures, iteration, crates" (body ending with the Claude Code footer), and stop for the owner's merge.

## Part 1b: trylobite (a fresh branch off main, after the detrytus PR merges)

### Task 9: The pin and the build

**Files:** Modify `detrytus.rev` (the merge commit; its own commit), `tools/server.py` (`--tryst`: build `servers/fsd/fsd-tryst.s` with `detrytus tryst tryst/fsd/lib.tst --crate tryfs=tryst/tryfs/lib.tst --section fs -S`, then the same `stack_budget` check), `Makefile` (`FSD_IMPL ?= rust`, `fsd-tryst.s` target, and `fsd.s`'s include chosen by it: `servers/fsd/fsd-impl.s` generated as one `.include` line), `.gitignore`; Test `tests/test_fsd_build.py` (the tool's stack check fails on a source over budget; both implementations' files are made by `make kernel`).

- [ ] **Step 1: Failing tests:** `test_tryst_fsd_builds_with_its_stack_checked`, `test_the_stack_check_fails_a_deep_tryst_fsd` (a scratch `tryst/fsd` whose `fsd_main` recurses past `FS_STACK_PAGES`: the tool exits non-zero naming the chain), `test_fsd_impl_selects_the_include`.
- [ ] **Step 2: Run** `uv run pytest tests/test_fsd_build.py`: FAIL. **Step 3: Implement** with a stub `tryst/fsd/lib.tst` whose `fsd_main` aborts. **Step 4: Run**: PASS; `make kernel` unchanged with `FSD_IMPL=rust` (byte-identical images).
- [ ] **Step 5: Commit** `build: build fsd from Tryst when asked`.

### Task 10: fsd in Tryst

**Files:** Create `tryst/fsd/lib.tst` (lib.rs), `sys.tst` (sys.rs: `extern fn` to `syscall`, `rt_words`, `fs_clock`, `fs_sum`, `fs_find`, `fs_slot_*`, `extern static` buffers, the word helpers), `win.tst` (win.rs: the block windows as tryfs's `Store`), `mode.tst` (mode bits by arithmetic: `fn bit(mode: Word, k: Word) -> bool` is `mode / 2^k % 2 == 1`, the powers of two as named constants), each with the Rust module's unit tests carried as `#[test]`s run by `make tryst-test`; Modify `Makefile` (`tryst-test` gains fsd's image, with `--crate tryfs`).

- [ ] **Step 1: Failing tests:** the Rust fsd's unit tests (`cargo test` in servers/fsd lists them), carried value for value; `mode::bits_match_the_rust_b32_reading` over every mode in `0..2^12` against a table generated once from the Rust (checked in as data).
- [ ] **Step 2: Run** `make tryst-test`: FAIL. **Step 3: Implement**: the Rust's `*const u8` and `usize` arguments become `*const Word`/`*mut Word` (`builtin::addr`, tryst.md 22) and `Word`; the buffers `extern static`s; fsd's start code stays `fs_main` in `servers/fsd/fsd.s`, which calls `fs$fsd_main` either way (Part 2's `lib/tryst-start.s` is for programs, not this section). Every Rust `iter()`/closure use rewritten to the slice methods, `for` bindings and `Option` helpers of tryst.md 0.5, keeping behaviour; a comment where a shape changed and why. **Step 4: Run** `make tryst-test`: PASS.
- [ ] **Step 5: Commit** `tryst: fsd in Tryst`.

### Task 11: fsd in Tryst in the guest

**Files:** Modify `Makefile`/CI (a CI step or job running the file tests with `FSD_IMPL=tryst`); `tests/` only where a test reads the Rust fsd's build directly.

- [ ] **Step 1:** Run the guest file tests with `FSD_IMPL=tryst make kernel` then `uv run pytest -n auto tests/test_files*.py tests/test_fsd*.py tests/test_fs*.py tests/test_permissions.py`: record every failure.
- [ ] **Step 2:** Fix the port (never the tests) until they pass; then the whole pytest suite with `FSD_IMPL=tryst`: PASS. The Review Focus stack line: `tools/server.py --tryst` reports the Tryst fsd's deepest chain, within budget.
- [ ] **Step 3:** Measure: `make benchmark` and `make fsbench` with each implementation; record steps and wall time per benchmark in the report.
- [ ] **Step 4: Commit** `tryst: fsd in Tryst passes the guest's file tests`.

### Task 12: Switch, docs, and the trylobite PR

**Files:** Modify `Makefile` (`FSD_IMPL ?= tryst`), CI (the default build runs the Tryst fsd; one job keeps building the Rust one while it stays), `CONTEXT.md` (entry "fsd in Tryst": the port, the mode-bit reading, what changed shape and why, the benchmark against Rust), `docs/roadmap.md` (milestone 4, stage 3, part 1), `AGENTS.md` (fsd's sources: a change to servers/fsd is made in tryst/fsd too until the Rust fsd goes).

- [ ] **Step 1:** Full checks: `make kernel`, `make tryst-test`, the pytest suite, `cargo test` for the Rust crates (unchanged), each its own command.
- [ ] **Step 2: Commit** `build: the guest runs the Tryst fsd`. Push, open the trylobite PR "fsd in Tryst" (body: the benchmark table, the owner's call on removing the Rust fsd, Claude Code footer), and stop for the owner.
