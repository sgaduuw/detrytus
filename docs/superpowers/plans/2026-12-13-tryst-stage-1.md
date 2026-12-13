# Tryst stage 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A first Tryst compiler (`detrytus tryst`) for the core language (primitives, functions, structs, enums, `match`, modules, inherent methods, `unsafe`, builtins), proven by running trynum's behaviour, as Tryst code, on the emulator.

**Architecture:** A new crate `rust/tryst` (lexer, parser, resolver, type checker, exhaustiveness, move and exclusivity checks, lowering) that emits the virtual-register assembly `detrytus_tc::alloc` already takes, so allocation, inlining, frames and the ABI are Trice's. A `--test` mode builds an image that runs `#[test]` functions on the bare machine.

**Tech Stack:** Rust 2024 in the detrytus workspace; `detrytus-tc` (back end), `detrytus-asm` (assembly), `detrytus-core` (tests).

**Spec:** `docs/superpowers/specs/2026-12-13-native-language-design.md` (read it first; "Decisions taken" is binding).

## Stage 1 scope, and one change to the spec's staging line

The spec says stage 1 is "proven on trynum". Most of trynum disappears in
Tryst: `Word`, `Tryte`, `Trit`, `DWord` and `Float` are primitives, and its
operator and `From` impls are traits (stage 2). What stays is trynum's
**behaviour**, and that is the proof: its model tests, the 4,733 cases of
`tests/floats.txt` run on Tryst's `Float`, and `decimal.rs` (shortest
round-trip float printing, a bignum) ported to Tryst with ternary limbs.
`binary.rs` (`B32`, `B64`, `Octet`) needs operator traits and moves to
stage 2. Task 12 updates the spec's stage 1 line to say this.

In stage 1: no traits, no generics, no closures, no heap (`Vec`, `String`,
`Box`), no `Drop` trait. The move checker tracks each local's
initialised/moved state now, which is the state drop flags read in stage 2.
The exclusivity check covers what stage 1 has: `inout` parameters, slices
and field projections. User-written projections come with stage 2.

## Global Constraints

- Crate `rust/tryst`, package `detrytus-tryst`, added to the workspace `members`; dependencies `detrytus-tc` and `detrytus-asm` only; dev-dependency `detrytus-core`.
- Sources end in `.tst`; the command is `detrytus tryst FILE [-o OUT] [--test]`.
- Errors print as `file:line: message`, the shape of `detrytus_tc::Error`; a refused program exits with `BAD_INPUT`, as `tc` does.
- Unimplemented features fail loudly: a construct the stage does not support is a compile error naming it ("traits are not supported yet (stage 2)"), never approximated.
- Output is part of the interface: CLI output is held to goldens in `rust/cli/tests/golden/` (`DETRYTUS_UPDATE_GOLDEN=1`).
- No em-dashes or double hyphens in prose, comments or commit messages.
- One concern per file (AGENTS.md); name spec constants (`TRYTE_MOD`, not `19683`), reuse `detrytus_core::trits` helpers only through `detrytus-tc`/`detrytus-asm`'s public items, or duplicate a three-line helper with a comment, since the crate may not depend on `detrytus-core` outside tests.
- `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` pass after every task, each run as its own command.
- Each test is watched failing once (break the guarded code, see red, restore), per AGENTS.md.

### Stage 1 language decisions (coordinator's calls, written into `docs/tryst.md` by Task 1)

- **Types:** `bool`, `Trit`, `Tryte`, `Word`, `DWord`, `Float`, `()`, `[T; N]` (N a constant `Word`), slices `[T]`, raw pointers `*const T` / `*mut T` (deref only in `unsafe`), structs, enums with data. No `usize`, no binary integer type.
- **Literals:** integers as Trice's (`42`, `0x2a`, `0t+0-`); unsuffixed literals take the expected type, else `Word`. `true`/`false`. Trit values are `Trit::Neg`, `Trit::Zero`, `Trit::Pos`. Float literals `1.5` are converted at compile time with round-to-nearest, ties toward zero (isa.md 7.11). A char literal `'a'` is a `Word` code point.
- **Operators:** `+ - * / %` wrap (`/`, `%` by zero trap, ISA 0.16); `&` `tmin`, `|` `tmax`, unary `-` negate, `<<` `>>` shift by trits; `== != < <= > >=` give `bool`; `<=>` gives `Trit`; `&&` `||` `!` on `bool` only. No implicit conversions; `as` converts between integer primitives (widening exact, narrowing wraps to the target's range) and `Word`/`Float` (`fcvt`).
- **Parameters:** `name: T` is a `let` borrow (read-only; a `Copy` primitive is passed by value), `inout name: T` exclusive, `sink name: T` moves. A call marks an `inout` argument `&mut x` and nothing else (no `&` sigil for `let`).
- **Bindings:** `let x = e;`, `let mut x = e;`. Binding a non-Copy place moves it, as Rust; a slice `a[i..j]` bound by `let` is a block-local borrow.
- **Statements:** `if`/`else`, `while`, `loop`, `for i in a..b` over `Word` ranges only, `break`, `continue`, `return`, `match` (exhaustive; `bool`, `Trit`, integer ranges with `_`, enums, nested patterns, `|`, bindings).
- **Items:** `fn`, `struct`, `enum`, `const`, `static` (immutable), `static mut` (access in `unsafe` only), `impl Type { fn ... }` with `self`, `inout self`, `sink self`, `mod name;` (file `name.tst` next to the parent), `use path::item;`, `pub`.
- **Indexing:** `a[i]` and `a[i..j]` bounds-checked; out of bounds panics.
- **Panics:** `panic("msg")`, `assert(c)`, `assert_eq(a, b)` (primitives only in stage 1) call the extern `tryst_panic(msg: [Tryte])`, which the start code provides and which never returns.
- **Builtins:** `builtin::NAME(...)`, named after instructions as Trice's are (trice.md section on builtins); those that touch memory, CSRs or `sys` need `unsafe`. The binary ones (`band`, `bor`, `bxor`, `bsh`, as the ISA has them) are builtins, not operators.
- **Strings:** a string literal is a `[Tryte]` of static data with no terminator. Encoding (refines the spec's "two or three trytes" to two): a code point `c <= 9841` is one tryte `c`; otherwise `c' = c - 9842` is two trytes, lead `-(1 + c' / 9842)` (−1 to −113) then `c' % 9842` (0 to 9,841). A negative tryte is always a lead, so `i` is a character boundary iff `i == 0` or `s[i-1] >= 0`.
- **Tests:** `#[test] fn name() { ... }`; `--test` builds an image whose start runs each test in source order, printing `test NAME ... ` before and `ok` after on the console, and exits 0. A panic prints `panicked: MSG` and exits 1 (panics abort, so the first failure ends the run).

## Review Focus

- **Wrapping at the edges:** `Word` and `Tryte` arithmetic at ±H27 and ±9,841, `DWord` products, `as` narrowing; expected: the ISA's wrap, never a host `i64` overflow in the compiler's constant folding. Test in Task 5 (constant folding) and Task 8 (run time).
- **A moved value used again,** including moved in one `match` arm or `if` branch and used after: expected a compile error naming the variable and the move's line. Task 7.
- **Two borrows of one place:** `swap(&mut a[0], &mut a[0])`, `f(&mut s, s.x)`, a slice of `a` alive while `a` is passed `inout`: expected a compile error. Task 7.
- **Non-ASCII in string literals and source:** a literal with `é` (one tryte), `€` (U+20AC, 8,364, one tryte) and `𝄞` (U+1D11E, two trytes); expected the encoding above, byte-exact. Task 2 (lexer) and Task 8 (data emitted).
- **Deep recursion and big frames:** a struct of 200 words passed by value and a recursion 1,000 deep; expected the ABI's struct-copy rule and correct results, no allocator failure. Task 9.

---

### Task 1: The stage 1 language document

**Files:**
- Create: `docs/tryst.md`
- Modify: `docs/abi.md` (new subsection "Enums" under 1. Data)

**Interfaces:**
- Produces: the reference every later task implements; section numbers later tasks cite.

- [ ] **Step 1: Write `docs/tryst.md`**, "Version 0.1, draft", in trice.md's style: 1 A program (a 20-line example using a struct, an enum, `match` on a `Trit`, an `inout` parameter and a test), 2 Lexical structure, 3 Types, 4 Expressions and operators (table), 5 Statements, 6 Items and modules, 7 Parameters and borrows (let/inout/sink, block-local projections, the exclusivity rule), 8 Moves, 9 `unsafe`, builtins and panics, 10 Strings (the encoding above), 11 Tests, 12 What stage 1 does not have yet. Every decision in "Stage 1 language decisions" above appears, nothing beyond it.
- [ ] **Step 2: Write abi.md's enum layout.** An enum is a struct of a tag then the largest payload: the tag is a tryte holding the variant's index counted from 0 in declaration order, unless any payload is word-aligned, in which case the tag is a word; payloads start at the tag's end, laid out by 1.2's struct rule. A fieldless enum is its tag alone. Bump abi.md's version to 0.2.
- [ ] **Step 3: Check the prose rules:** `grep -n -- '—\|--' docs/tryst.md docs/abi.md` prints only table rules.
- [ ] **Step 4: Commit** `docs: Tryst 0.1 language, stage 1, and enum layout in the ABI`. Open this as its own PR for the owner (spec decisions are the owner's); Tasks 2 to 8 may proceed meanwhile, Task 9 waits for the enum layout to be approved.

### Task 2: Crate and lexer

**Files:**
- Create: `rust/tryst/Cargo.toml`, `rust/tryst/src/lib.rs`, `rust/tryst/src/error.rs`, `rust/tryst/src/lex.rs`
- Modify: `Cargo.toml` (workspace `members`)
- Test: unit tests in `rust/tryst/src/lex.rs`

**Interfaces:**
- Produces: `pub struct Error { pub file: String, pub line: usize, pub message: String }` with `Display` as `detrytus_tc::Error`; `pub enum Tok { Ident(String), Int(i128), Float(String), Str(Vec<i64>), Char(i64), Keyword(&'static str), Punct(&'static str) }`; `pub struct Token { pub tok: Tok, pub line: usize }`; `pub fn tokens(src: &str, file: &str) -> Result<Vec<Token>, Error>`. `Str` holds the encoded trytes.

- [ ] **Step 1: Write the failing tests**: `lexes_items` (`fn f(inout x: Word) -> Trit {}` gives the keyword/ident/punct sequence), `balanced_literal` (`0t+0-` is `Int(8)`), `literal_must_fit_word` (`7625597484988` is an error naming the line), `strings_encode_trytes` (`"aé€𝄞"` is `[97, 233, 8364, -12, 966]`: 0x1D11E = 119,070, c' = 109,228, lead −(1 + 11) = −12, then 109,228 − 11 · 9,842 = 966), `char_literal_beyond_tryte` (`'𝄞'` is `Char(119070)`), `bad_escape` (`"\q"` is an error).
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst lex` and see them fail to compile.
- [ ] **Step 3: Implement** the lexer; keywords are `as break const continue else enum false fn for if impl in inout let loop match mod mut pub return self sink static struct test true unsafe use while`; escapes as Trice's.
- [ ] **Step 4: Run** `cargo test -p detrytus-tryst lex`: PASS. Run clippy and fmt.
- [ ] **Step 5: Commit** `tryst: crate and lexer`.

### Task 3: Syntax tree and parser

**Files:**
- Create: `rust/tryst/src/syntax.rs` (the tree), `rust/tryst/src/parse.rs`
- Test: unit tests in `rust/tryst/src/parse.rs`

**Interfaces:**
- Consumes: `tokens`, `Token`, `Error`.
- Produces: `pub struct Module { pub items: Vec<Item> }`; `pub enum Item { Fn(FnDef), Struct(StructDef), Enum(EnumDef), Const(ConstDef), Static(StaticDef), Impl(ImplDef), Mod { name: String, public: bool, line: usize }, Use { path: Vec<String>, line: usize } }`; `pub enum Mode { Let, Inout, Sink }`; `pub struct Param { pub name: String, pub mode: Mode, pub ty: TypeExpr }`; `pub struct Expr { pub kind: ExprKind, pub line: usize }`; `pub fn parse(tokens: &[Token], file: &str) -> Result<Module, Error>`. Every node carries `line`.

- [ ] **Step 1: Write the failing tests**: `precedence` (`a + b * c <=> d` parses with `<=>` binding tightest of the comparisons, as trice.md's table), `inout_call` (`f(&mut x, y)` marks the first argument inout), `match_patterns` (enum with bindings, `Trit::Neg | Trit::Zero`, range `1..=9`, `_`), `impl_receivers` (`self`, `inout self`, `sink self`), `test_attribute` (`#[test] fn t() {}` sets `FnDef::test`), `unsupported_trait` (`trait T {}` is an error containing "stage 2"), `struct_literal_in_if_condition_needs_parens` (as Rust: `if x == S { .. } {}` is refused).
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst parse`: FAIL.
- [ ] **Step 3: Implement** a recursive-descent parser with a precedence table for expressions.
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: syntax tree and parser`.

### Task 4: Modules and name resolution

**Files:**
- Create: `rust/tryst/src/load.rs` (files and `mod`), `rust/tryst/src/resolve.rs`
- Test: `rust/tryst/tests/resolve.rs` (writes files to a temp dir, as `rust/tc/tests/programs.rs` does)

**Interfaces:**
- Consumes: `parse`.
- Produces: `pub struct Program { pub items: Vec<(Path, Item)> }` with every name in every expression and type resolved to a `pub enum Def { Fn(ItemId), Struct(ItemId), Enum(ItemId), Variant(ItemId, usize), Const(ItemId), Static(ItemId), Local(LocalId), Builtin(&'static str), Prim(Prim) }`; `pub fn load(root: &Path) -> Result<Program, Error>`.

- [ ] **Step 1: Write the failing tests**: `mod_loads_sibling_file` (`mod num;` reads `num.tst`), `private_item_refused` (using a non-`pub` fn of another module is an error naming it), `unknown_name` (error with the line), `shadowing_in_blocks` (inner `let x` shadows, outer restored), `cyclic_use_resolves` (two modules `use` each other's functions), `missing_mod_file` (error naming the expected path).
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test resolve`: FAIL.
- [ ] **Step 3: Implement** loading (paths relative to the parent file, each file once) and scoped resolution.
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: modules and name resolution`.

### Task 5: Type checking

**Files:**
- Create: `rust/tryst/src/types.rs` (the type representation and layout sizes), `rust/tryst/src/check.rs` (expressions and statements), `rust/tryst/src/consts.rs` (constant evaluation)
- Test: `rust/tryst/tests/check.rs`

**Interfaces:**
- Consumes: `Program`, `Def`.
- Produces: `pub enum Ty { Bool, Trit, Tryte, Word, DWord, Float, Unit, Array(Box<Ty>, i64), Slice(Box<Ty>), Ptr(bool, Box<Ty>), Struct(ItemId), Enum(ItemId), Never }`; `pub fn is_copy(ty: &Ty) -> bool` (primitives, pointers, and arrays of copy types); `pub struct Typed { pub program: Program, pub types: HashMap<ExprId, Ty> }`; `pub fn check(p: Program) -> Result<Typed, Error>`; `pub fn eval_const(e: &Expr, ...) -> Result<i128, Error>` wrapping as the ISA does.

- [ ] **Step 1: Write the failing tests**: `literal_takes_expected_type` (`let t: Tryte = 9841;` ok, `= 9842;` is an error "does not fit a tryte"), `no_implicit_conversion` (`Word + Tryte` refused, `w + t as Word` ok), `condition_must_be_bool` (`if 1 {}` refused; `if t <=> u {}` refused, "a Trit is not a bool: match on it"), `logic_on_bool_only` (`Trit::Pos && x` refused), `const_wraps` (`const C: Word = 7625597484987 + 1;` gives −7625597484987), `unsafe_needed` (deref of `*const Word`, a `static mut` read, `builtin::sys` outside `unsafe` refused), `binary_is_builtin` (`builtin::band(a, b)` types as `Word`), `methods_resolve` (`impl P { fn norm(self) -> Word }` and `p.norm()`), `inout_needs_mut_place` (`f(&mut 3)` and `f(&mut x)` for a non-`mut` `x` refused).
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test check`: FAIL.
- [ ] **Step 3: Implement** bidirectional checking: an expected type flows into literals; otherwise literals are `Word`.
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: type checking`.

### Task 6: Exhaustiveness

**Files:**
- Create: `rust/tryst/src/exhaust.rs`
- Test: `rust/tryst/tests/exhaust.rs`

**Interfaces:**
- Consumes: `Typed`.
- Produces: `pub fn check_matches(t: &Typed) -> Result<(), Error>`; the error names a missing case ("Trit::Zero not covered", "Shape::Ring { .. } not covered", "Word values not covered: add `_`").

- [ ] **Step 1: Write the failing tests**: `trit_needs_three` (two arms of three refused, naming the third), `bool_needs_two`, `nested_enum` (`Some(Trit::Pos)` style nesting through a user enum: missing inner case named), `integer_needs_wildcard`, `unreachable_arm_warns` (an arm after `_` is a warning in `Output::warnings`, as Trice's warnings are), `or_patterns_cover`.
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test exhaust`: FAIL.
- [ ] **Step 3: Implement** the usefulness algorithm (Maranget, "Warnings for pattern matching", 2007) over constructors: `bool` 2, `Trit` 3, enums their variants, integers infinite.
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: match exhaustiveness`.

### Task 7: Moves, initialisation and exclusivity

**Files:**
- Create: `rust/tryst/src/flow.rs` (per-function control-flow graph over the checked tree), `rust/tryst/src/moves.rs`, `rust/tryst/src/exclusive.rs`
- Test: `rust/tryst/tests/borrows.rs`

**Interfaces:**
- Consumes: `Typed`, `is_copy`.
- Produces: `pub fn check_moves(t: &Typed) -> Result<MoveInfo, Error>` where `pub struct MoveInfo { pub maybe_moved: HashSet<LocalId> }` lists locals whose moved state differs by path (stage 2's drop flags); `pub fn check_exclusive(t: &Typed) -> Result<(), Error>`.

- [ ] **Step 1: Write the failing tests**: `use_after_move` (a non-copy struct passed `sink` then read: error naming the variable and the move's line), `move_in_one_branch` (moved in `if`, used after: error; `maybe_moved` contains it when not used after), `move_out_of_borrow_refused` (moving a field out of a `let` parameter), `read_before_init` (`let x: Word; f(x);`), `same_place_twice` (`swap(&mut a, &mut a)` and `swap(&mut a[0], &mut a[0])`: error; `swap(&mut a[0], &mut a[1])` with constant indices: ok), `inout_and_read` (`f(&mut s, s.x)`: error), `slice_alive_across_inout` (`let v = a[0..3]; g(&mut a); h(v);`: error; without the `h(v)` after: ok, since the slice is dead), `slice_cannot_escape` (returning a slice, storing one in a struct field: error "a borrow cannot outlive its block").
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test borrows`: FAIL.
- [ ] **Step 3: Implement** forward dataflow for init/moved state per local and field path; exclusivity by place overlap (same local and overlapping field/index path; non-constant indices overlap) while a borrow is live (live = used later in its block).
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: moves, initialisation and exclusivity`.

### Task 8: Lowering scalars and control flow

**Files:**
- Create: `rust/tryst/src/lower.rs` (functions, statements, expressions on scalars), `rust/tryst/src/emit.rs` (module assembly: data, strings, entry)
- Modify: `rust/tryst/src/lib.rs` (`pub fn compile(path: &Path) -> Result<Output, Error>`, `pub struct Output { pub assembly: String, pub warnings: Vec<String> }`)
- Create: `rust/tryst/tests/start.s` (start code: `bare.s`'s layout, plus `tryst_panic` printing `panicked: ` and its message, then power-off with 1)
- Test: `rust/tryst/tests/run.rs` (helpers `run(src) -> (i64, String)` and `stop(src) -> Outcome`, as `rust/tc/tests/programs.rs`)

**Interfaces:**
- Consumes: `Typed`, `MoveInfo`; `detrytus_tc::alloc::{Func, vreg, finish, inline, inline_cost}`.
- Produces: `pub fn compile(path: &Path) -> Result<Output, Error>`; symbol names `module.path.fn` with `.` separators (`main` stays `main`).

- [ ] **Step 1: Write the failing tests** in `run.rs`: `returns_word` (`fn main() -> Word { 42 }` exits 42), `wraps_at_word_edge` (H27 + 1 is −H27, as `trits::wrap`), `tryte_narrowing` (`9842 as Tryte` is −9841), `trit_match_is_one_br3` (the assembly of a three-arm `Trit` match contains exactly one `br3`), `division_by_zero_traps` (`stop` gives the trap with cause 10), `recursion` (fib 20), `for_range`, `string_literal_trytes` (printing `"é€𝄞"` through `putc` per tryte gives the encoded values), `bounds_check_panics` (`a[3]` on `[Word; 3]` prints `panicked: index out of bounds` and exits 1), `inout_scalar` (`fn inc(inout x: Word)` changes the caller's local), `float_ops` (`1.5 * 2.0 == 3.0` uses `fmul`).
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test run`: FAIL.
- [ ] **Step 3: Implement** lowering to `Func` bodies over virtual registers, scalars in registers, `inout` and non-copy `let` as pointers, locals whose address is taken in frame slots (`Func::slots`).
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: lowering scalars and control flow`.

### Task 9: Lowering aggregates and enums

Waits for Task 1's enum layout to be approved.

**Files:**
- Create: `rust/tryst/src/layout.rs` (struct, array and enum layout per abi.md 1.2 and the new enum section; uses `detrytus_tc::ast::lay_out` if its rule matches, else its own with a test that they agree on structs)
- Modify: `rust/tryst/src/lower.rs`
- Test: `rust/tryst/tests/run.rs`

**Interfaces:**
- Consumes: Task 8's lowering.
- Produces: `pub fn size_of(ty: &Ty) -> i64`, `pub fn align_of(ty: &Ty) -> i64`, `pub fn field_offset(s: ItemId, field: usize) -> i64`, `pub fn variant_offset(e: ItemId, variant: usize) -> i64`.

- [ ] **Step 1: Write the failing tests**: `struct_by_value` (a 3-field struct passed `let`, returned by value), `struct_layout_matches_trice` (a Trice struct and the same Tryst struct give the same offsets, compiled both ways), `enum_with_data` (an `Option`-like user enum built, matched, its payload read), `enum_tag_word_aligned` (a variant with a `Word` payload makes a word tag, per abi.md), `big_struct` (200 words passed by value and summed), `deep_recursion` (1,000 calls deep), `slice_of_array_field` (`s.buf[2..5]` passed to a `let` slice parameter, length 3).
- [ ] **Step 2: Run**: FAIL.
- [ ] **Step 3: Implement** aggregates in memory: `let` passes a pointer, `sink` uses abi.md's struct rule (pointer to a caller copy), results of struct type return through a caller-provided slot pointer in `a0`, as `ll`'s `sret` lowering does.
- [ ] **Step 4: Run**: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `tryst: aggregates and enums`.

### Task 10: The command and the test runner

**Files:**
- Create: `rust/cli/src/tryst.rs`
- Modify: `rust/cli/src/main.rs` (dispatch `tryst`, usage text), `rust/cli/Cargo.toml` (`detrytus-tryst`), `rust/tryst/src/lib.rs` (`pub fn compile_tests(path: &Path) -> Result<Output, Error>`), `rust/tryst/src/emit.rs` (the test entry)
- Test: `rust/cli/tests/golden/` (new transcripts: `tryst_hello`, `tryst_error`, `tryst_test_pass`, `tryst_test_fail`)

**Interfaces:**
- Consumes: `compile`; `rust/cli/src/program.rs`'s boot ROM and image writing, as `tc.rs` uses them.
- Produces: `detrytus tryst FILE` (assembly to stdout), `-o X.s` / `-o X.dti`, `--test` (an image of the tests); `detrytus run` runs the result.

- [ ] **Step 1: Write the goldens' inputs** under the golden directory's convention: a hello program printing through the platform console, a program with a type error (transcript shows `file:line: message` and the exit status), a test file of two passing tests, and one with a failing `assert_eq` as its second test (transcript: `test a ... ok`, `test b ... panicked: assert_eq failed`, exit 1).
- [ ] **Step 2: Run** `DETRYTUS_UPDATE_GOLDEN=1 cargo test -p detrytus-cli --test golden`, then read the diff: the four new transcripts and nothing else.
- [ ] **Step 3: Implement** the command and the test entry (calls each `#[test]` in source order between the two prints).
- [ ] **Step 4: Run** `cargo test -p detrytus-cli --test golden` without the variable: PASS; clippy, fmt.
- [ ] **Step 5: Commit** `cli: detrytus tryst, and Tryst test images`.

### Task 11: The proof: trynum's behaviour in Tryst

**Files:**
- Create: `rust/tryst/tests/trynum/model.tst` (trynum's `tests/model.rs` and `spellings.rs` cases that concern Word, Tryte, Trit and DWord, as `#[test]` functions), `rust/tryst/tests/trynum/decimal.tst` (`crates/trynum/src/decimal.rs` ported: `Big` with `Word` limbs of 3^18 instead of 16 bits, `shortest`, `write` into an `inout [Tryte; 64]` with a length), `rust/tryst/tests/trynum/floats.txt` (copied from trylobite `crates/trynum/tests/floats.txt`, with its header naming the source commit)
- Create: `rust/tryst/tests/trynum.rs` (builds and runs `model.tst`; generates a Tryst test from `floats.txt`, the cases as a `static` array of records, one `#[test]` per operation, and runs it)

**Interfaces:**
- Consumes: `compile_tests`, Task 8's `run` helper pattern.
- Produces: nothing later tasks use; this is the stage's evidence.

- [ ] **Step 1: Write the Rust harness** and the Tryst tests: every non-`show` line of `floats.txt` checks the primitive operation's result word-exactly; every `show` line checks `decimal.tst`'s output string; `model.tst` holds the Word, Tryte, Trit and DWord cases.
- [ ] **Step 2: Run** `cargo test -p detrytus-tryst --test trynum`; any failure is a compiler bug to fix in the task that owns it (with a regression test there), not a test to loosen.
- [ ] **Step 3: Record the figures** in the commit message: number of cases, steps to run `floats` on the emulator.
- [ ] **Step 4: Run** the full workspace: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`.
- [ ] **Step 5: Commit** `tryst: trynum's model and floats run as Tryst`.

### Task 12: Documentation

**Files:**
- Modify: `AGENTS.md` (the "Where code goes" table: `docs/tryst.md`, `rust/tryst/src/`, `rust/tryst/tests/`; the opening list of tools), `CONTEXT.md` (an entry "Tryst stage 1": the string encoding's two-tryte form and why, the stage 1 proof being trynum's behaviour rather than its code, exclusivity checked from stage 1), `docs/superpowers/specs/2026-12-13-native-language-design.md` (stage 1's "Proven on trynum" becomes "Proven on trynum's behaviour: its model tests, floats.txt and decimal.rs"; `binary.rs` listed under stage 2)

- [ ] **Step 1: Edit** the three files.
- [ ] **Step 2: Check** `grep -n -- '—\|--' AGENTS.md CONTEXT.md` shows nothing new.
- [ ] **Step 3: Commit** `docs: Tryst stage 1 in AGENTS and CONTEXT`.
