# Tryst stage 5, part 2: the assembler in Tryst

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An assembler written in Tryst that gives the same trytes, names and errors as `detrytus asm`, on the bare machine under test and as `bin/asm` in trylobite.

**Architecture:** The passes and their rules are the Rust's: read, `.gp`, lay out until every pair fits, emit. The data is not. The source text is kept once; a statement is numbers that point into it; every name is a number; an operand keeps where its text starts and ends, and one that is an expression is read into tokens once and evaluated from them in each round. An error rebuilds the text it quotes from the source line, so nothing is kept for it. Files come through a trait with two implementations: the disk device under test, and trylobite's file calls.

**Tech Stack:** Tryst, in `tryst/asm/`. Rust (no new dependencies) for the comparison tests and the changes to `detrytus-asm`.

**Spec:** `docs/superpowers/specs/2026-12-31-tryst-stage-5-design.md` (binding, with the amendments below), `docs/assembler.md` and `docs/isa.md`.

## For the owner to decide

Approving this plan accepts these. Each settles something the design left open, or departs from it.

1. **The assembler counts in 54 trits, a `DWord`, and an address fits a `Word`, in both versions.** The Rust counts in 128 bits, takes addresses up to 64, and `docs/assembler.md` names no limit. The largest value it computed on any `.s` file of either repository that assembles alone, and on the largest program we compile, is 3^27, about 7.6 × 10^12 (MEASURED); a `DWord` holds 2.9 × 10^25. A value past it becomes the error the Rust already has for its own limit, `number too large` or `value too large`. An address, or the end of what is laid out, past a word's ±3,812,798,742,493 becomes `address N is out of range`, which today comes only past 64 bits: `.org 30000000000000` is accepted, though no hart can reach it (MEASURED). The other way, 128-bit numbers in Tryst and addresses of two words in every statement, is code and memory for a case nobody has.
2. **Outside quotes and comments, only ASCII letters, digits and blanks count.** The Rust lower-cases `ADDÄ` to `addä`, takes a no-break space for a blank and ends a line at U+2028, as the Python before it did. That takes Unicode tables in Tryst. Instead, a line ends at LF, CR LF or CR, and a blank is a space, a tab, a vertical tab or a form feed. No `.s` file has such a character outside a comment (MEASURED). Errors then show characters past ASCII as they are.
3. **An expression nests at most 100 levels,** in both. Today 10,000 open parentheses crash the Rust assembler with a stack overflow, and 300 do in a debug build on a test's thread (MEASURED). The deepest in either repository, and in the largest compiled program, is 1 (MEASURED); `.gp` and the `c.` forms add a few.
4. **No `.dti` file from the Tryst one.** The design says "to an image". A `.dti` is packed binary with its names as JSON, and nothing in the guest reads one (`tools/fs.py` does, on the host). The Tryst assembler gives the trytes and names; the test compares both with the Rust's, and `bin/asm` writes a program file, which is what the guest runs.
5. **trylobite fetches `tryst/asm` from detrytus at the pinned commit,** with a shallow `git fetch` into its cache, by a small tool beside `tools/install-detrytus`. The alternatives: a copy in trylobite, which drifts, or the source inside the `detrytus` command, which makes every install carry it.
6. **Limits, on tryfs with its tests (174,635 lines, five rounds of layout): 100 trytes of heap a line, the source text included, by how far the heap grows and not by what is held, and 130,000 steps a line.** From the trial port, text and statements take 72 trytes a line (MEASURED), and addresses, names and the image some 12 more (REASONED). A `Vec` that doubles leaves its old blocks behind, so the large ones are reserved once from a count of the lines. The Rust takes 98,000 host instructions a line (MEASURED), and the trial took 0.55 to 1.27 steps for each. At these limits 280,000 lines take 28 M trytes and three minutes at 195 M steps a second, inside the design's 50 M and five minutes. A pull request that passes a limit stops for the owner's word.

## Global Constraints

- **The Rust is the reference.** Where the Tryst differs, the Tryst is wrong, unless the difference is one of decisions 1 to 3, which change the Rust first. Any other bug found in the Rust is fixed in both, in a pull request of its own.
- **For every input: the same trytes at the same addresses, the same labels and symbols, or the same error with the same `file:line` and the same source line under it.** Left out are the host's own words for a file it cannot read, and running out of memory.
- No input panics the Tryst assembler, or runs it out of stack. Out of memory is a message.
- Not ported: objects (`-c`), the linker, relaxing, listings, `--mix`, the disassembler. `.global` and `.part` are checked, end an open pair, and do nothing else, as in the Rust without `-c`. The one use of the disassembler outside listings, the message that a `c.` instruction's full form does not fit, is met in Task 5.
- No change to the Tryst language or compiler. What the port finds missing is written down for the owner, not added.
- One concern per file. Each file names the Rust file it follows.
- Each new test is watched failing once. Each rule is broken once in the Tryst, and a break that nothing notices gets a test.
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` each run as their own command and are judged by exit status, never through a pipe. Emulator runs are bounded by `--max-steps`.
- No em-dashes and no double hyphens in prose. Text in the repository does not cite this plan's tasks.
- Commits end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Agents never merge and never force-push.

## Files

| File | Holds | Follows |
|---|---|---|
| `tryst/asm/lib.tst` | `assemble(files, path)`, and what it gives: runs of trytes, names, or an error | `assembler.rs`, `run` |
| `tryst/asm/files.tst` | the trait: read a file to text, the current directory, and a path's real name | `source.rs`, `resolve` |
| `tryst/asm/names.tst` | text to number and back: a hash table over one `String` | |
| `tryst/asm/token.tst` | operand text to tokens, numbers in bases 10, 3 and 16, escapes | `expr.rs`, `token` |
| `tryst/asm/source.tst` | lines, labels, operands, includes, local labels | `source.rs` |
| `tryst/asm/gp.tst` | `.gp` | `gp.rs` |
| `tryst/asm/expr.tst` | the value of tokens | `expr.rs`, `Parser` |
| `tryst/asm/isa.tst` | mnemonics, registers, CSRs, fields, encoding and what decode refuses | `core/isa.rs` |
| `tryst/asm/operands.tst`, `pseudo.tst` | operands to fields; pseudo-instructions | the same names |
| `tryst/asm/slots.tst` | `c.` forms, and which slot an instruction fits | `slots.rs`, `core/compressed.rs` |
| `tryst/asm/decimal.tst` | decimal text to a `Float` | `core/float.rs`, `from_decimal` |
| `tryst/asm/layout.tst`, `emit.tst` | the two passes | `assembler.rs` |
| `tryst/asm/fault.tst` | an error, and the text it quotes | `error.rs`, `pyrepr.rs` |
| `tryst/asm/bare/main.tst`, `bare/disk.tst` | the program under test, and the disk by polling | `docs/platform.md` |
| `rust/cli/tests/tryst_asm.rs` | the comparison | |

## How the comparison works

The test packs a case's files into a disk image: a directory of paths and lengths, then the text, one character in one tryte or two as Tryst holds it. The bare program reads that, assembles the first file, and writes its result to the same disk: the error, or each run of trytes and the names in order. The test reads it back and compares it with `detrytus_asm::assemble` on the same files. One built program serves every case; a run starts it afresh. Errors in an included file name it by its real path, so the test packs files under those; the trait's real name on the bare machine is the path joined and folded. Source without a file name, as on standard input, is a case of its own: errors say `line N:`, includes start from the current directory, and one more level of them is allowed.

- **In `cargo test`:** the 83 cases of `asm.toml` that give source on standard input, every `.s` in the repository, and the errors below. Cases run in parallel, as `golden.rs` does.
- **By hand, and in CI when `tryst/asm`, `rust/asm` or `rust/core/src/{isa,compressed,float}.rs` changes:** a test marked `#[ignore]` that takes a list of files from `TRYST_ASM_FILES`. In CI that is what the compiler makes of the repository's larger Tryst programs, in a release build.
- **By hand on trylobite's files,** before Tasks 5 to 7 are proposed: that same test, given trylobite's `.s` files and compiled programs, the 174,635 lines among them. The pull request gives the figures. In trylobite, `bin/asm` is then checked against the host's assembler in the guest.

## Tasks

Tasks 1 to 6 are one detrytus pull request each. Task 7 is trylobite's.

### Task 1: the Rust assembler's limits

Files: `rust/asm/src/{expr,source,text,pyrepr,operands}.rs`, `docs/assembler.md`, `rust/cli/tests/golden/asm.toml`.

- [ ] Tests that fail today: a literal one past a `DWord` in each base; a sum, a product and a negation that pass it; the same at the limit itself, which must work; an address one past a word, by `.org`, by a section, and by data that runs over; 101 levels of parentheses and of signs, in a debug build; `ADDÄ`, a no-break space, U+2028 in a comment and in a string.
- [ ] One function in `expr.rs` holds the range, and literals, sums and products go through it. The text of the two messages stays.
- [ ] **A distance past the range is an error, never the linker's.** `offset`, `la` and `Reach::check` take a failed `add_scaled` for an address the linker places. So `.org -3` and `j 170141183460469231731687303715884105726` today give a jump to itself and exit status 0 (MEASURED). A smaller range would make that easier to meet.
- [ ] The sums outside `expr.rs` are checked or cannot pass the range: `.word`'s wrap, `split_constant`, `tmap`, `low3`, `next_centre`, `.balign`, a section's load minus run, an address plus its shift, and the running address plus a size. Addresses are checked in layout.
- [ ] A depth in `Parser`, counted in `atom`. The message: `nested more than 100 deep in 'TEXT'`.
- [ ] ASCII case, blanks and line ends. `repr` escapes ASCII control characters only.
- [ ] `docs/assembler.md` gives the limits on values, addresses and nesting, and what a blank and a line's end are. `word_char` and `.float`'s `trim` follow the same rules.
- [ ] Every `.s` of both repositories and the compiled programs assemble to the same bytes as before.

### Task 2: names, tokens and the reader

Files: `names.tst`, `token.tst`, `source.tst`, `files.tst`, `fault.tst`, `bare/`, `tryst_asm.rs`.

- [ ] The disk by polling, and the test's side of it, first with a program that copies its input back.
- [ ] `names.tst`: the trial's table. The names the assembler knows (mnemonics, registers, CSRs, directives) go in first, in a fixed order, so each has a known number and a `match` is on that.
- [ ] Tokens in one `Vec[Word]`: a kind and a number in one word, a value past that in the words after. A token that cannot be read is noted, and reported when the operand is evaluated, before anything else in it: `.word y @ 2` is `cannot parse ' @ 2'` even if `y` is not defined.
- [ ] Read from the text, not from tokens: registers (`r-1` is one, `r - 1` and `r-01` are not), table and CSR names, which win over a symbol, fence sets, `.section` names, the name in `.equ` (`.equ a+b, 5` is accepted), `.float` and strings.
- [ ] Statements: line, file, mnemonic, first label, first operand. Local labels become names here, and `1b` and `1f` refer to them, by spelling: `01:` is not `1:`.
- [ ] Includes: nested, 32 deep, a file that includes itself, a missing one, labels on the line.
- [ ] Compared: each statement's labels, mnemonic and number of operands with `source::parse`, and every error of reading.

### Task 3: values, layout and the plain instructions

Files: `expr.tst`, `isa.tst`, `operands.tst`, `pseudo.tst`, `layout.tst`, `emit.tst`, `lib.tst`.

- [ ] Expressions from tokens. "Not defined yet" stays apart from other faults: `li` takes its long form for it.
- [ ] `isa.tst`, and a test that writes the Rust's table of instructions, CSRs and registers and the Tryst's, and compares them, so a new instruction cannot be left out.
- [ ] What `decode` refuses in an encoded word, with its messages.
- [ ] The order of the phases, each over the whole file: reading, local labels, `.gp`, layout, emit. So a later line's error can come first.
- [ ] Layout: `.equ`, `.org`, `.align`, `.balign`, `.section` with load and run addresses, data, and each instruction's size. `.zero` takes a negative count and moves back. When a line fails, the first `.assert` before it that fails or is malformed is reported in its place; one that cannot be evaluated yet is passed over, and binding the last labels does not look back.
- [ ] Emit, an address written twice, and the section that wrote it first.
- [ ] Compared: images, names and errors of every source without slots, `.gp` or `.float`.

### Task 4: `.gp`, `.float`

- [ ] `.gp`: the symbol and the `.gp` value are evaluated on their own first, and errors quote those. Only a fault of the difference quotes `(x) - (y)`, or `((x) - (y))` in a load or store.
- [ ] `decimal.tst`: big numbers as limbs of base 3^18, as `library/float_text.tst` has them. Compared with `float_literal` on 10,000 seeded literals, half ways and the ends of the range among them. An exponent is read past a `Word`, up to 64 bits: `1e5000000000000` is infinity. The library does not offer it yet: nothing else asks for it.

### Task 5: slots

- [ ] `c.` forms, and every slot value against the Rust's `compress`: all 3^11 through `expand`, and each instruction at the edges of each form.
- [ ] `.compress`: rounds until every pair fits. A round clears values and addresses; it reads no text again. An error while a slot is tried means the instruction does not fit and is laid out in full, so no message is built there.
- [ ] The message that quotes the full instruction: the text the disassembler gives, for the forms a `c.` mnemonic can stand for only.
- [ ] Now everything is compared, with nothing left out. The compiled programs join.

### Task 6: size and speed

- [ ] Steps, and the most memory held, for the large inputs, against the limits of decision 6. The profile says where steps go, by function.
- [ ] If a limit is missed, what the profile shows on top gets its plain remedy. One is known: dropping or truncating a `Vec` of plain values walks each element. Its remedy is in the compiler or the library, so it is brought to the owner.
- [ ] The figures go in the design's Evidence, beside the estimates they replace: the first ratio of guest steps to host instructions for a whole program, for part 3.

### Task 7: `bin/asm` (trylobite)

Files there: `bin/asm/main.tst`, `tools/detrytus-source`, `Makefile`, `tests/`, a decision record.

- [ ] The tool of decision 5, and the build and CI that call it.
- [ ] `asm FILE -o OUT`, over trylobite's file calls. Without `-o` it refuses and says so. An error goes to standard error and the exit status is 1; no file is left half written.
- [ ] The current directory and a path's real name, for the trait. trylobite's documents name no symbolic links, so a real name is the path joined and folded.
- [ ] The program file, as `tools/fs.py`'s `program_file` makes it, with its refusals: outside `V_USER` to `USER_TOP`.
- [ ] In the guest: a program is assembled and run, and its file equals the host's. An error's text equals the host's.
- [ ] How many pages and how much memory it takes, in the pull request.

## Risks

- **Errors are where the two will differ.** The Rust reports what it meets first, and it reads some operands twice and some never. The Tryst evaluates in the same order, and an operand's fault is raised only there. Beside the known cases, a seeded test breaks one character of a good source at a time and compares the two answers.
- **Messages quote text that is not in the source:** renamed local labels, `.gp`, pseudo-instructions. Each of the three has a builder in `fault.tst` and its own cases.
- **`isa.rs` is then written twice.** Task 3's table test, and the comparison, fail when only one changes.
- **CI time.** The cases in `cargo test` are short runs. If they add more than a minute, the slowest go to the ignored set.

## Self-review

- Each part of the design's "Part 2" has a task: `asm` to an image (2 to 5), files through a trait (2), equal images and errors (all), `bin/asm` and the program file (7). Its wide-number risk is decision 1. The plan was reviewed against the Rust once, and what that found is in it.
- Every directive, pseudo-instruction and `c.` form of `docs/assembler.md` falls in Tasks 3 to 5.
