# Tryst stage 2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tryst gains generics, traits, `Option`/`Result`/`?`, tuples, projections, word atomics and a thread-safety rule, and its first real port: trylobite's tryfs, in Tryst, passing the Rust crate's test cases on the emulator.

**Architecture:** The stage 1 compiler (`rust/tryst/`) checks generic code once, as written, against its bounds, and monomorphises only at lowering, so every pass before lowering sees one generic body. A prelude in Tryst (`Option`, `Result`, `Order`, `UnsafeCell`, `AtomicWord`) ships inside the compiler. The trylobite port is a new `tryst/tryfs/` tree built by the pinned `detrytus tryst`, beside the unchanged Rust crate.

**Tech Stack:** Rust 2024 in the detrytus workspace (`detrytus-tryst` on `detrytus-tc`'s back end); Tryst `.tst` sources and the Makefile and CI in trylobite.

**Spec:** `docs/superpowers/specs/2026-12-20-tryst-stage-2-design.md` (binding), on top of `docs/tryst.md` 0.2 and `docs/superpowers/specs/2026-12-13-native-language-design.md`.

## Global Constraints

- Stage 1's constraints hold (plan `2026-12-13-tryst-stage-1.md`, Global Constraints): crate deps `detrytus-tc` and `detrytus-asm` only, errors as `file:line: message`, refused programs exit `BAD_INPUT`, goldens for CLI output, one concern per file, named spec constants, each test watched failing once.
- What stage 2 does not have is refused with an error naming it and its stage: operator traits, `dyn`, macros, closures, the heap, `Send`, `Drop` (now stage 3), crate imports.
- No binary in the language: no binary integer type, no binary operators, no `usize`. No stored reference: a borrow is never a type argument, a tuple element, a field or a binding of a generic type.
- Syntax per tryst.md 12.1: generics in square brackets (`Option[V]`, `fn get[Q]`), no `&` in types, `from` for projections, `inout x` at the call.
- ABI `docs/abi.md` 0.3; an instantiated function is an ordinary function under it; any ABI change bumps the version with a CONTEXT entry.
- Prose: no em-dashes or double hyphens, in docs, comments and commit messages. Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- detrytus: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` pass after every task, each run as its own command and judged by exit status.
- trylobite: its Rust crates do not change; the port lands only after the detrytus PR is merged by the owner and `detrytus.rev` moves to it.
- Agents never merge and never force-push; a branch behind its base gets the base merged in.

### Stage 2 language decisions (coordinator's calls, written into `docs/tryst.md` 0.3 by Task 1)

- **Generics:** `fn max[T: Ord](a: T, b: T) -> T`, `struct Pair[A, B] { .. }`, `enum Option[T] { None, Some(T) }`, `impl[T] Pair[T, T] { .. }`; bounds `T: A + B` inline or in `where`. Type arguments are inferred at calls; `f[Word](x)` and `Option[Word]::None` give them explicitly.
- **Traits:** `trait Store { fn load(inout self, b: Word) -> Result[Slot, Error]; fn grow(inout self) { .. } type Key; }` with default bodies and associated types; `impl Store for MemStore { .. }`; `impl[T: Eq] Eq for ..` is refused (see derive). Calls `x.m()` and `Trait::m(x)` resolve statically. Coherence: an `impl` lives in the module of the trait or of the type.
- **Derive:** `#[derive(Copy, Clone, Eq, Ord)]` on structs and enums. `Eq` gives `==`/`!=`, `Ord` gives `<`, `<=`, `>`, `>=` and `<=>` (field order, then variant order). `Eq`, `Ord`, `Copy`, `Clone` are compiler-known traits that are only derived, never written by hand in stage 2 (hand-written ones would be operator traits). Bounds may name them.
- **Tuples:** `(a, b)`, types `(Word, bool)`, `t.0`, tuple patterns; laid out as a struct of the same fields.
- **Prelude** (`rust/tryst/src/prelude.tst`, embedded with `include_str!`, in scope everywhere): `Option[T]`, `Result[T, E]` with `is_some`, `is_none`, `unwrap`, `expect(msg)`, `unwrap_or`, `ok_or`, `is_ok`, `is_err`, `map_err` absent (closures, stage 3); `Order { Relaxed, Acquire, Release, AcqRel, SeqCst }`; `UnsafeCell[T]`; `AtomicWord`.
- **`?`:** on `Result[T, E]` in a function returning `Result[_, E]` (same `E`, no conversion), and on `Option[T]` in a function returning `Option[_]`.
- **`if let P = e { } else { }` and `while let P = e { }`.**
- **Projections:** `fn words(self) -> [Word] from self`; the named parameter must be `self` or a parameter whose mode is `let` or `inout`; the result is a block-local borrow of it.
- **Methods on primitives:** `checked_add`, `checked_sub`, `checked_mul`, `checked_div`, `checked_rem`, `checked_neg` on `Tryte`, `Word`, `DWord`, each returning `Option`; `wrapping_*` of the same; `abs`, `min`, `max`, `signum` (a `Trit`); narrowing `Word::to_tryte(self) -> Option[Tryte]`.
- **Overflow in test builds:** under `--test`, `+ - *` and unary `-` on `Tryte`, `Word`, `DWord` panic with `arithmetic overflow` instead of wrapping; plain builds wrap as before.
- **Address of a place:** `builtin::addr(place)` gives `*const T`, `builtin::addr_mut(place)` gives `*mut T` (the place must be `mut`); both need `unsafe`.
- **Atomics:** `builtin::lr(p, o)`, `sc(p, w, o) -> Trit`, `cas(p, expect, new, o) -> Word`, `amoswap`, `amoadd`, `amomin`, `amomax(p, w, o) -> Word`, `amotlut(p, table, o) -> Word` with a constant table; `p: *mut Word`; `o` must be a constant `Order`; all need `unsafe`. Orderings map as detrytus#116's recon: Relaxed none, Acquire `.aq`, Release `.rl`, AcqRel and SeqCst `.aqrl`; ordered plain loads and stores take that recon's fences.
- **`fetch_add` wraps** in every build, as the machine's `amoadd` does (the call the design left to the plan): an atomic counter is modular, and a `cas` loop in test builds would change which instruction runs. Recorded in CONTEXT.
- **Thread safety:** a type is `Sync` unless it holds an `UnsafeCell` or a raw pointer, directly or through fields or type arguments, and has no `unsafe impl Sync for T {}`. A non-`mut` `static` whose type is not `Sync` is refused: "a static shared between threads must be Sync". `AtomicWord` is marked `Sync`. (Owner to confirm this concrete form when reviewing the plan.)

## Review Focus

- **A bound that fails deep inside an instantiation:** `x == y` where `x: Option[Pair[S, Word]]` and `S` does not derive `Eq`; expected a compile error at the comparison naming `S` and `Eq`, never a lowering panic. Test in Task 4.
- **One generic, several layouts in one program:** `Option[Tryte]`, `Option[[Word; 5]]` and `Option[Pair[Word, bool]]` used side by side, returned and matched; expected separate, correct code and no symbol clash. Test in Task 7.
- **Instantiation that never ends:** `fn f[T](x: T) { f((x, x)); }`; expected an error naming the function and the depth (limit 64), not a hang. Test in Task 7.
- **A borrow smuggled into a value:** `let t = (a[0..2], 1);`, `Some(s.words())` where `words` returns a projection, a generic `T` instantiated at a slice borrow; expected each refused as a stored borrow. Test in Task 6.
- **Atomics misused:** a non-constant `Order`, `amoadd` on a `*mut Tryte`, an ordered `cas` outside `unsafe`; expected compile errors; and on the machine, `fetch_add` at `Word::MAX` wraps in a `--test` build. Test in Task 10.

---

## Part 1: detrytus (one branch, one PR at the end of Task 12)

### Task 1: The stage 2 language document

**Files:** Modify `docs/tryst.md` (version 0.3), `docs/superpowers/specs/2026-12-13-native-language-design.md` (stage 2 line: "Proven on tryfs", `binary.rs` withdrawn, `Drop` to stage 3).

- [ ] **Step 1:** Write the decisions above into tryst.md as new sections (generics, traits and derive, tuples, the prelude, `?` and `if let`, projections, primitive methods, overflow in test builds, atomics and `Sync`), each with an example like section 1's; update section 12 (what is still missing, with stages; `Drop` to stage 3) and 12.1.
- [ ] **Step 2:** Check: tryst.md has no em-dash or double hyphen in prose; every example parses as the later tasks will accept (Task 2 adds them as parse tests).
- [ ] **Step 3: Commit** `docs: tryst.md 0.3, stage 2's language`.

### Task 2: Syntax

**Files:** Modify `rust/tryst/src/lex.rs` (`trait`, `type`, `where`, `from` stop being reserved-only), `rust/tryst/src/syntax.rs`, `rust/tryst/src/parse.rs`. Test: `rust/tryst/tests/parse_review.rs`, new `rust/tryst/tests/parse_generic.rs`.

**Interfaces:** Produces `syntax::Generics { params: Vec<GenericParam { name, bounds: Vec<Path> }>, wheres: Vec<(TypeExpr, Vec<Path>)> }` on `FnDef`, `StructDef`, `EnumDef`, `ImplDef`; `Item::Trait(TraitDef { name, generics, items: Vec<TraitItem> })`, `TraitItem::{Fn(FnDef with optional body), Type(name)}`; `ImplDef { generics, trait_: Option<Path>, self_ty, items, unsafe_: bool }`; `Attr::Derive(Vec<Name>)`; `TypeExpr::{Generic(Path, Vec<TypeExpr>), Tuple(Vec<TypeExpr>)}`; `ExprKind::{Tuple, TupleField(e, u32), Try(e), IfLet(Pat, e, Block, Option<Block>), WhileLet(Pat, e, Block)}`; `Pat::Tuple`; `FnDef.returns_from: Option<Name>`.

- [ ] **Step 1: Failing tests:** each tryst.md 0.3 example parses; `fn f[T](x: T)` vs `a[i]` disambiguated by position (generic brackets follow a type or function name in a type or path position); `x < y > z`-like comparisons still parse as comparisons; `((a))` is a parenthesised expression, `(a,)` a one-tuple; `e?` binds tighter than unary; `-> [Word] from self` parses.
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test parse_generic`: FAIL.
- [ ] **Step 3: Implement** in `parse.rs`; keep the 1,000-level depth cap.
- [ ] **Step 4: Run**: PASS, and all stage 1 tests still pass; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: stage 2 syntax`.

### Task 3: Names: generics, traits, the prelude

**Files:** Modify `rust/tryst/src/resolve.rs`, `rust/tryst/src/load.rs`; Create `rust/tryst/src/prelude.tst` (declarations only for now: `Option`, `Result`, `Order`). Test: `rust/tryst/tests/resolve.rs`.

**Interfaces:** Produces `Def::{TypeParam(ItemId, u32), Trait(ItemId), AssocType(ItemId, u32)}`; `Program.impls: Vec<ImplInfo { item, trait_: Option<ItemId>, generics }>`; the prelude loads as module `prelude`, its items visible unqualified in every module unless shadowed.

- [ ] **Step 1: Failing tests:** a type parameter is in scope in its item's signature and body only; `Option`/`Some`/`None`/`Ok`/`Err` resolve without `use`; a local `enum Option` shadows the prelude's; an `impl` of a trait outside the trait's and the type's module is refused ("an impl belongs with its trait or its type"); duplicate type parameters refused.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: generics, traits and the prelude in name resolution`.

### Task 4: Types and checking of generic code

**Files:** Modify `rust/tryst/src/types.rs`, `rust/tryst/src/check.rs`, `rust/tryst/src/check/item.rs`, `rust/tryst/src/check/pattern.rs`; Create `rust/tryst/src/check/traits.rs` (bounds, impl lookup, method resolution, derive). Test: `rust/tryst/tests/check.rs`, new `rust/tryst/tests/traits.rs`.

**Interfaces:** `Ty::Struct(ItemId)` and `Ty::Enum(ItemId)` become `Ty::Adt(ItemId, Vec<Ty>)`; new `Ty::Param(ItemId, u32)`, `Ty::Tuple(Vec<Ty>)`, `Ty::Assoc(Box<Ty>, ItemId, u32)`; `pub fn subst(ty: &Ty, args: &[Ty]) -> Ty`; `is_copy` honours `derive(Copy)` and a `T: Copy` bound; `Typed` gains `calls: HashMap<ExprId, Callee { item, type_args: Vec<Ty> }>` (type arguments may contain `Param` of the enclosing item) and `derives: HashMap<ItemId, Vec<Derived>>`.

- [ ] **Step 1: Failing tests:** `generic_body_checked_once` (`fn f[T](x: T) -> T { x + x }` refused: "T has no `+`"); `bound_allows_method` (`fn g[S: Store](inout s: S) { s.load(1)?; }` ok); `missing_bound_at_call` (`max(a, b)` with a type lacking `Ord` refused, naming the type and `Ord`); the Review Focus deep-bound case; `derive_eq_needs_fields_eq`; `copy_derive_needs_copy_fields`; `tuple_types` (`let (a, b) = (1, true);`); `primitive_methods` (`w.checked_add(1)` is `Option[Word]`); `assoc_type_resolves`; inference of type arguments from arguments and from the expected return type; `hand_written_eq_refused`.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement** bidirectional checking with type variables unified per call; never instantiate a body here. **Step 4: Run**: PASS, every stage 1 test passes; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: generic types, traits and derive in the checker`.

### Task 5: `Option`, `Result`, `?`, `if let`, `while let`, matches

**Files:** Modify `rust/tryst/src/prelude.tst` (the methods listed above), `rust/tryst/src/check.rs`, `rust/tryst/src/exhaust.rs`, `rust/tryst/src/exhaust/usefulness.rs`. Test: `rust/tryst/tests/exhaust.rs`, new `rust/tryst/tests/options.rs` (checks only; running waits for Task 7).

- [ ] **Step 1: Failing tests:** `?` on `Result` with a different `E` refused ("? needs the same error type"); `?` in a function returning `Word` refused; `if let Some(x) = o` binds `x`; a `match` on `Option[Trit]` missing `Some(Trit::Zero)` refused with that witness; tuple patterns checked for exhaustiveness; `while let` over a counter.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement**; exhaustiveness substitutes type arguments when expanding a generic enum's variants. **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: Option, Result, ? and if let`.

### Task 6: Flow: projections, tuples, generics in the move and exclusivity checkers

**Files:** Modify `rust/tryst/src/flow.rs`, `rust/tryst/src/flow/lower.rs`, `rust/tryst/src/moves.rs`, `rust/tryst/src/exclusive.rs`, `rust/tryst/src/check/place.rs`. Test: `rust/tryst/tests/borrows.rs`.

- [ ] **Step 1: Failing tests:** a projection's result is a borrow of the named parameter for its block (`let w = k.words(); k.grow(); w[0]` refused when `grow` takes `inout self`); `from` naming a `sink` parameter refused; the Review Focus smuggled-borrow cases; moving out of one tuple field leaves the other usable; a value of type parameter `T` without `Copy` moves on use; a `T: Copy` value does not.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: projections and generics in the move and exclusivity checks`.

### Task 7: Monomorphisation and lowering

**Files:** Create `rust/tryst/src/lower/mono.rs` (the worklist of instances, naming, the depth limit); Modify `rust/tryst/src/lower.rs`, `rust/tryst/src/lower/call.rs`, `rust/tryst/src/lower/aggregate.rs`, `rust/tryst/src/lower/matching.rs`, `rust/tryst/src/types.rs` (layouts of `Adt` with arguments and of `Tuple`), `rust/tryst/src/emit.rs`. Test: `rust/tryst/tests/run.rs`, `rust/tryst/tests/aggregates.rs`, `rust/tryst/tests/options.rs`.

**Interfaces:** `pub struct Instance { item: ItemId, args: Vec<Ty> }`; symbol `module.name[Arg,Arg]` sanitised to assembler-legal `module.name$Arg$Arg` (types spelt as `types::name` gives them); unused generic items emit nothing; instance depth limit 64 with error "instantiating NAME goes deeper than 64 levels".

- [ ] **Step 1: Failing tests:** run on the machine: the Review Focus three-layouts case; `max[Word]` and `max[Tryte]` in one image; a generic `Stack[T, N]`-like struct over an array; derived `==` and `<=>` on a struct and an enum; tuple returns (`fn split(w: Word) -> (Tryte, Word)`); `?` propagating through three calls; `Option` methods; trait default method called on two types; the endless-instantiation case refused.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement**: lowering walks from `main` (or the tests) and instantiates on demand; `subst` every type before layout. **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: monomorphisation`.

### Task 8: Primitive methods, overflow in test builds, and #164

**Files:** Modify `rust/tryst/src/lower/expr.rs`, `rust/tryst/src/lower/dword.rs`, `rust/tryst/src/lib.rs`, `rust/tryst/src/start.s` if a new panic message needs it. Test: `rust/tryst/tests/run.rs`, `rust/tryst/tests/test_runner.rs`, new `rust/tryst/tests/deep.rs`.

- [ ] **Step 1: Failing tests:** `checked_add` at `Word::MAX` is `None`, `wrapping_add` wraps, `to_tryte` of 9,842 is `None`; under `--test`, `Word::MAX + 1` prints `panicked: arithmetic overflow` and exits 1, and the same program built plain wraps; `Tryte` and `DWord` likewise; #164: an expression nested 1,000 deep compiles in a debug build on the test harness's default thread (no 256 MB worker needed), and 1,001 is refused as today.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement**; the overflow check is the builder's choice of instructions, the #164 fix the builder's (explicit stacks in the deepest passes, or a smaller frame per level), but the depth cap and its message stay. **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: primitive methods, overflow traps in test builds, deep expressions (#164)`.

### Task 9: The memory map

**Files:** Modify `rust/tryst/src/start.s`, `rust/tryst/src/emit/statics.rs`, `docs/tryst.md` (the map), and `docs/abi.md` only if the stack's place is ABI. Test: `rust/tryst/tests/run.rs`, new `rust/tryst/tests/big_statics.rs`.

- [ ] **Step 1: Failing tests:** a program with `static mut DISK: [Word; 1594323]` (243 blocks of 6,561 words) writes its last and first word and reads them back; its `.dti` is smaller than 100,000 bytes (zero data is reserved, not stored); a program of 60,000 trytes of code runs as one image; the stack still overflows into a guard and stops loudly, not into data.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement**: code and data from page 2 upward, zero-initialised statics in reserved sections, the stack from the top of RAM down (shape is the builder's within this). **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: a memory map with room for big statics`.

### Task 10: Atomic builtins and the back end

**Files:** Modify `rust/tc/src/alloc.rs` (`effects()` arms for `lr`, `sc`, `cas`, `amoswap`, `amoadd`, `amomin`, `amomax`, `amotlut`, and fences; no load reuse across them), `rust/tryst/src/check.rs` (builtin signatures, constant `Order`), `rust/tryst/src/lower/call.rs`. Test: `rust/tc/tests/` (a unit test of `effects` for each), new `rust/tryst/tests/atomics.rs`.

- [ ] **Step 1: Failing tests:** back end: `cas` records `rd` as read and written; a load before and after an `amoadd` to the same address is not merged. Tryst: each builtin's result on the machine (`cas` success and failure, `amoadd` wrapping at `Word::MAX`, `amotlut` with a min table, `lr`/`sc` pair success); each `Order` emits the suffix and fences above (checked on the assembly text); the Review Focus misuse cases refused.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS, and Trice's own tests unchanged; clippy, fmt.
- [ ] **Step 5: Commit** `tc, tryst: word atomics (#116)`.

### Task 11: `UnsafeCell`, `addr`, `Sync` and `AtomicWord`

**Files:** Modify `rust/tryst/src/prelude.tst`, `rust/tryst/src/check/traits.rs` (`Sync`), `rust/tryst/src/check/item.rs` (statics), `rust/tryst/src/lower/place.rs` (`addr`, `addr_mut`), the load-reuse rules so a shared borrow of an `UnsafeCell` is never assumed unchanged. Test: `rust/tryst/tests/atomics.rs`, `rust/tryst/tests/check.rs`.

**Interfaces:** prelude `struct UnsafeCell[T]` with `new(sink v: T)`, `get(self) -> *mut T` (in `unsafe` only); `struct AtomicWord` with `new(w: Word)`, `load(self, o: Order) -> Word`, `store(self, w: Word, o: Order)`, `swap`, `compare_exchange(self, current: Word, new: Word, o: Order) -> Result[Word, Word]`, `fetch_add`, `fetch_min`, `fetch_max(self, w: Word, o: Order) -> Word`; `unsafe impl Sync for AtomicWord {}`.

- [ ] **Step 1: Failing tests:** `static COUNT: AtomicWord = AtomicWord::new(0);` compiles and `fetch_add` on it from two calls gives 0 then 1; `static C: UnsafeCell[Word]` refused with the `Sync` message; a struct holding a `*mut Word` in a `static` refused unless marked; `addr` outside `unsafe` refused; `addr_mut` of a non-`mut` place refused; a loop reading `a.load(Relaxed)` around an `inout` call that changes it sees the new value.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: UnsafeCell, Sync and AtomicWord`.

### Task 12: Documentation, goldens, and the detrytus PR

**Files:** `docs/tryst.md` (match what was built), `CONTEXT.md` (entry "Tryst stage 2, built": the calls in this plan, `fetch_add` wraps, the `Sync` rule's concrete form, a word futex for `AtomicWord` locks recorded for trylobite, the deferred items still deferred), `AGENTS.md` (`rust/tryst/src/` row: `lower/mono`, `check/traits`, `prelude.tst`), goldens under `rust/cli/tests/golden/` if CLI output changed.

- [ ] **Step 1:** Update the files; `DETRYTUS_UPDATE_GOLDEN=1 cargo test -p detrytus-cli --test golden` only if output changed, and review the diff.
- [ ] **Step 2:** Run the three checks, each on its own; all exit 0.
- [ ] **Step 3: Commit** `docs: Tryst stage 2`, push the branch, open the detrytus PR ("Tryst stage 2: generics, traits, atomics", body ending with the Claude Code footer), and **stop for the owner's merge**. Part 2 starts only after it.

## Part 2: trylobite (a fresh branch off main, after the detrytus PR merges)

### Task 13: The tree, the build, the first modules

**Files:** Modify `detrytus.rev` (the merge commit), `Makefile` (targets `tryst` and `tryst-test`), `.github/workflows/` CI (a step `make tryst-test` after the detrytus install); Create `tools/layout-tst` (writes `tryst/tryfs/layout.tst` from `include/layout.s`'s `.equ` lines, as `pub const NAME: Word = value;`), `tryst/tryfs/lib.tst`, `consts.tst`, `key.tst`, `sum.tst`, `extent.tst`, `bits.tst`, each with its Rust module's tests as `#[test]` functions. `tryst/tryfs/layout.tst` is generated and git-ignored.

- [ ] **Step 1: Failing tests:** the Rust unit tests of `consts`, `key`, `sum`, `extent` and `bits`, carried value for value (`Vec` data as static arrays); `bits` as a trit set (27 blocks a word, `0` out, `+` in, `|` union, `&` intersection, summaries and count kept) passes `bits.rs`'s three tests and a new one over 19,683 blocks.
- [ ] **Step 2: Run** `make tryst-test`: FAIL (nothing built). **Step 3: Implement** the modules and the targets; `tryst-test` builds each test image with `detrytus tryst --test` and runs it with `detrytus run`, failing on the first non-zero exit. **Step 4: Run** `make tryst-test`: PASS; `make kernel` and the Rust crates' tests unchanged.
- [ ] **Step 5: Commit** `tryst: tryfs's first modules in Tryst`.

### Task 14: The file system and its in-memory store

**Files:** Create `tryst/tryfs/store.tst` (`trait Store`), `mem.tst` (the in-memory store: a fixed `static mut` array of blocks sized for the largest carried test, fixed arrays for undo, dirty and kept), `node.tst`, `fs.tst`, `tree.tst`, `data.tst`, `inline.tst`, `ops.tst`; tests `tests.tst`, `data_tests.tst`, `inline_tests.tst`.

- [ ] **Step 1: Failing tests:** `node.rs`'s test, and `tests.rs` (52), `data_tests.rs` (22), `inline_tests.rs` (18) carried value for value. A Rust function taking `Option<&[Word]>` or using a closure is rewritten (two functions, or a flag and a slice) with a comment saying why.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run** `make tryst-test`: PASS.
- [ ] **Step 5: Commit** `tryst: tryfs's file system in Tryst`.

### Task 15: The remaining suites, the stage 3 list, and the PR

**Files:** Create `supers_tests.tst`, `reserve_tests.tst`, `power.tst`, `check.tst`, `check_tests.tst`, `model_tests.tst` as far as they need no heap; `tryst/tryfs/STAGE3.md` listing every Rust test not carried, by name, with what it needs (heap, closure); Modify trylobite `CONTEXT.md` (entry "tryfs in Tryst": the tree, Rust copies stay until their last Rust user moves, `bits` as trits), `docs/roadmap.md` (milestone 4, stage 2: proven on tryfs).

- [ ] **Step 1: Failing tests:** the carried cases of the suites above.
- [ ] **Step 2: Run**: FAIL. **Step 3: Implement.** **Step 4: Run** `make tryst-test`: PASS; every Rust test of tryfs is either carried or in `STAGE3.md` (a script compares the names).
- [ ] **Step 5: Commit** `tryst: the rest of tryfs's tests`, push, open the trylobite PR ("tryfs in Tryst", Claude Code footer), and stop for the owner.
