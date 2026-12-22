# Trython: a Python-like scripting language for trylobite

Status: proposed, 2026-12-22, for the owner's review. Settled by the
owner: the name, and that Trython is its own language with Python's look
rather than a subset of Python. Everything else here is a proposal.
Builds on Tryst (`docs/tryst.md` 0.5.1) and on the stage 3 design
(`2026-12-21-tryst-stage-3-design.md`), whose part 2 it waits for.

## Intent

trylobite has a shell for running programs and Tryst for writing them,
and nothing in between: no language for twenty lines that read a file,
count something and print it. Trython fills that gap. It is an
interpreter, written in Tryst, that runs in the guest as `/bin/trython`.

It is also a proof for Tryst. `sort`, `grep` and `ls` use the heap
lightly; an interpreter lives on it, with nested collections, strings
built at run time and large `match`es.

What success looks like: a script file starting `#!/bin/trython` runs
from trylobite's shell, a prompt accepts the same language, and a script
that keeps to what Trython shares with Python prints what CPython prints.

## The language

### What it takes from Python

Indentation, `def`, `if`/`elif`/`else`, `while`, `for .. in`, `break`,
`continue`, `return`, `pass`, `global`, `match`/`case`, assignment to
several names (`a, b = b, a`), augmented assignment, chained comparisons
(`0 <= i < n`), `x if c else y`, `in`, `is None`, slices `a[i:j]`,
negative indices, and f-strings with plain `{expression}` parts.

Scope is Python's: a name assigned anywhere in a function is local to
it unless declared `global`. Functions are values, take positional
arguments, and may have default values. A default is evaluated once, at
the `def`, as in Python.

Files end in `.try`. Identifiers are ASCII, as in Tryst.

### Values

| Kind | Values |
|------|--------|
| `None` | itself |
| `bool` | `True`, `False` |
| `trit` | `Neg`, `Zero`, `Pos` |
| `int` | a `Word`: 27 trits, ±3,812,798,742,493 |
| `float` | the machine's float |
| `str` | immutable text, indexed by code point |
| `list`, `dict`, `tuple` | as Python's; a `dict` keeps insertion order |
| `range`, `file`, functions | made by `range`, `open` and `def` |

`bool`, `trit` and `int` are three kinds, as in Tryst, and do not mix:
`True + 1` is an error and `Pos == 1` is `False`. `int(t)` gives −1, 0
or 1, and `trit(n)` gives the sign of a number.

### Where it differs from Python

This table is the contract. A difference that is not in it is a bug.

| | Trython | Python |
|---|---|---|
| `a <=> b` | a `trit`: `Neg`, `Zero` or `Pos` | no such operator |
| `and`, `or`, `not` on two trits | Kleene: minimum, maximum, negation | no trits |
| `if t:` with a trit | an error: use `match` | no trits |
| `x << n`, `x >> n` | times 3ⁿ; divided by 3ⁿ, rounded to nearest | powers of 2 |
| `a & b`, `a \| b` | tritwise minimum and maximum | bitwise |
| `^`, `~` | an error; `-x` flips every trit | bitwise |
| `0t+0-` | a balanced-ternary literal | a syntax error |
| `0b`, `0o` | an error; `0x` stays | binary, octal |
| integer overflow | an error | grows without limit |
| `bool` | not a number; `True == 1` is `False` | an `int` |
| a float as a dict key | an error | allowed |
| `float` | the machine's 27-trit float, so other digits print | a 64-bit double |
| `sorted(xs, key)` | the key by position | by keyword only |
| `type(x)` | the kind's name, a string | a type object |
| `argv`, `exists`, `exit` | built in | in `sys` and `os.path` |

`//` floors and `%` takes the divisor's sign, as in Python, although the
machine's `div` and `rem` truncate. `/` always gives a float. `**` gives
an `int` for two `int`s when the exponent is not negative, else a float.

**Three-valued logic.** `and` and `or` keep Python's rule on other
values: they give one of their operands, and skip the right side when
the left decides. On trits, "decides" is Kleene's: `Neg and x` is `Neg`
and `Pos or x` is `Pos` without looking at `x`; `Zero` never decides. A
trit with a value of another kind is an error, since neither rule is
plainly meant.

**The three-way branch** is `match`, with no new syntax:

```python
def find(xs, want):
    lo = 0
    hi = len(xs) - 1
    while lo <= hi:
        mid = (lo + hi) // 2
        match xs[mid] <=> want:
            case Neg:
                lo = mid + 1
            case Zero:
                return mid
            case Pos:
                hi = mid - 1
    return None
```

A `case` is a literal (negative numbers and the trit names included),
several joined by `|`, or `_`. Patterns that bind or take values apart
are refused by name in v1. As in Python, no matching case means nothing
runs.

**Truth.** `if`, `while` and `not` take Python's truth of a value:
`None`, `False`, zero and empty are false. A trit has none, because
`Zero` would have to be called false and it means neither.

**Comparison.** `==` across kinds is `False`, except that an `int` and a
`float` compare by value. `<`, `<=>` and the rest across kinds, `int`
with `float` aside, are errors. `<=>` works wherever `<` does: numbers,
trits, strings, and lists and tuples element by element.

### Built-in functions and methods

- Functions: `print`, `input`, `len`, `range`, `int`, `float`, `str`,
  `repr`, `bool`, `trit`, `list`, `tuple`, `dict`, `type`, `abs`, `min`,
  `max`, `sum`, `sorted`, `enumerate`, `ord`, `chr`, `open`, `exists`,
  `exit`; and the list `argv`.
- `str`: `split`, `join`, `strip`, `startswith`, `endswith`, `find`,
  `replace`, `upper`, `lower`.
- `list`: `append`, `pop`, `insert`, `extend`, `index`, `sort`,
  `reverse`.
- `dict`: `get`, `keys`, `values`, `items`, `pop`.
- `file`: `read`, `readline`, `write`, `close`, and `for line in f`.

`type(x)` gives the kind's name as a string. `sorted(xs, key)` takes its
key function by position. `print` puts spaces between its arguments and
ends the line; it has no `sep` or `end` until keyword arguments exist.

### Errors

A run-time error stops the script, prints where it happened and the
calls that led there, and exits with 1:

```text
count.try:12: in main
count.try:5: in tally
error: int and str cannot be added
```

A syntax error is one `file:line: message`, exit 2, before anything
runs. There is no `try` in v1, so a file that cannot be opened ends the
script; `exists` covers the common check. At the prompt an error returns
to the prompt and keeps the globals.

## The interpreter

Source goes to tokens (with indent and dedent), to a tree, to bytecode,
to a stack machine. The parts, one file each, in trylobite's
`bin/trython/`:

| Part | Job |
|------|-----|
| `lex` | source to tokens |
| `parse` | tokens to a tree, its nodes in one `Vec`, children by index |
| `compile` | the tree to bytecode; decides local or global |
| `op` | the instruction set, used by `compile` and `vm` |
| `value` | `Value`, the object store, equality, ordering, hashing |
| `dict` | the hash table |
| `vm` | the run loop, frames, errors with their call lines |
| `lib` | the built-in functions and methods |
| `main` | arguments, reading a file, the prompt |

**Values and objects.** Tryst has no stored references, so objects refer
to each other by index:

```rust
enum Value { None, Bool(bool), Trit(Trit), Int(Word), Float(Float), Obj(Word) }

enum Object {
    Str(String), List(Vec[Value]), Tuple(Vec[Value]), Dict(Dict),
    Func(Func), Range(Word, Word, Word), File(File),
}
```

`Value` is `Copy`; every object is in one `Vec[Object]`. That needs no
`unsafe` and no `dyn`, and cycles are harmless. Its cost is
exclusivity: with one object borrowed `inout`, no other can be read, so
`a.extend(b)` copies `Value`s across by index. Methods must be written
with that in mind, and `a.extend(a)` is a test.

**Memory.** v1 never frees an object until the process ends. The ceiling
is a long-running script or prompt that keeps making strings. The
upgrade is mark and sweep over the object store, and the stack machine
is chosen partly for it: every live `Value` is on the machine's stack,
in a global or in a constant, never only in a Tryst local across an
instruction that allocates. That rule holds from v1, though nothing
collects yet.

**Calls** push a frame on a `Vec`, so Trython recursion does not use the
Tryst stack. Depth is limited (729 calls) and going past it is an error
with a message. Code that does recurse in Tryst (the parser, printing or
comparing nested lists) has a depth limit too, so that a list holding
itself is an error or prints `[...]`, never a crash.

**Integers** use `checked_add` and its siblings, and a `None` from them
is Trython's overflow error.

**The dict** keeps its entries in insertion order in a `Vec`, with a
separate table of indices whose size is a power of three, so a slot is
the low trits of the hash.

**Strings** are Tryst's encoding, one tryte for a code point up to 9,841
and two above it. An object records its length in code points. When that
equals its length in trytes, as for nearly all text, indexing is direct;
otherwise it walks from the start. Ordering is by code point, so it cannot
compare trytes directly: a two-tryte character starts with a negative
tryte and would sort before every letter.

## What Trython needs from stage 3 part 2

This is the reason to write the design now. Part 2's plan can check its
APIs against this list; anything it leaves out, Trython works around or
waits for.

1. `Vec[T]` for `T` that is not `Copy` and owns heap memory, with an
   element reached by projection, both read-only and `inout`, including
   as the subject of a `match`.
2. Overwriting an element drops the old one, and an element can be taken
   out by leaving another in its place (a `replace` or `swap`).
3. `Vec`: `push`, `pop`, `insert`, `remove`, `truncate`, `reverse`, and
   appending a slice of a `Copy` type.
4. `String`: append a code point and a slice; compare; view as a slice.
5. `Word` and `Float` to text and back, with failure as a value and not a
   panic. trynum's decimal code, ported in stage 1, is the base.
6. A sort whose comparison closure may change what it captures, so that
   it can record "these cannot be compared" and stop caring.
7. Reading a file and a line, writing, arguments, and exit status, with
   errors as `Result`s.
8. Running out of memory ends the process with a message, not with
   silent damage. Trython does not need to recover from it.

## Producers and acceptors

Each of these is made in one place and judged in another, so each has one
definition that both use:

| Made | Judged | Shared definition |
|------|--------|-------------------|
| instructions, by `compile` | `vm` | the enum and its encoding in `op` |
| `repr` of a value | `lex` | one escape table; `repr` of a number, string, trit or collection reads back as an equal value |
| `str(n)` | `int(s)`, the lexer | one digit reader |
| a key's hash | a key's equality | both in `value`: equal keys hash equal, which is why floats are refused as keys |
| kind names in errors | `type(x)` | one function |

## Testing

Scripts with expected output, run in the guest by trylobite's tests:

- **Shared scripts** keep to what Trython and Python have in common. The
  test runs each under the host's CPython as well and compares, so
  CPython is the oracle and no expected output is written by hand. They
  do not print floats, whose digits differ; own scripts cover those.
- **Own scripts** cover each row of the differences table, with recorded
  output.
- **Refused scripts**: every construct v1 leaves out gives an error that
  names it.

The dimensions the scripts must cross, as a matrix in the plan:

- each binary operator with each pair of kinds, errors included;
- strings of one-tryte characters, two-tryte characters, and both, for
  every string operation;
- where code runs: top level, in a function, at the prompt;
- the edges of `int` (largest, smallest, one past each), and negative
  operands for `//`, `%` and `>>`;
- the same object on both sides (`a.extend(a)`, `a == a`), and an object
  that holds itself.

## Speed: measure first

Trython is an interpreter on an emulated machine, and nobody has measured
what that costs. The run loop is the part that decides it, and it can be
measured before part 2 exists: a loop over a fixed array of instructions
needs no heap, and Tryst on the bare machine compiles it today.

So the first step is that measurement: a counting loop and a recursive
`fib`, as hand-written bytecode, against the same two in Tryst, in guest
steps and in seconds. The owner decides on the result whether v1 goes
ahead as designed. No target is given here, because any number would be
invented.

## Order of work

1. The measurement above. It needs nothing that is not on `main`.
2. Wait for stage 3 part 2, with the list above as input to its plan.
3. `lex`, `parse`, `compile`, `value` and `vm` up to numbers, functions
   and `print`; the test runner with both kinds of script.
4. Strings, lists, tuples, dicts and their methods.
5. Files, `argv`, `#!` and the prompt.

Steps 3 to 5 are one trylobite pull request each.

## Non-goals for v1

Each is refused by name, never approximated:

- classes, exceptions, generators, `with`, `import`, decorators, `async`;
- nested functions, `lambda`, comprehensions, keyword arguments, `*args`;
- slices with a step, format specifiers in f-strings, sets, bytes;
- integers larger than a word;
- starting other programs (part 2's trystd core does not cover it).

The likely first additions, in order: `try`/`except`, starting programs,
comprehensions, keyword arguments.

## Anti-goals

- Drifting into "almost Python": a difference is in the table or is fixed.
- Binary by the back door: no bitwise meaning for any operator.
- `unsafe` in the interpreter. If it needs some, the design is wrong or
  Tryst lacks something, and either is worth knowing.

## Approaches

**How it runs.** A stack machine over bytecode (proposed); walking the
tree directly; or compiling to native code. Walking the tree is less
code, but it keeps live values in Tryst locals, where a collector cannot
find them, and uses the Tryst stack for recursion. It is the quick
option, and it would be rewritten when memory needs collecting. Native
code would need a dynamic runtime as large as this interpreter first.

**Own language or subset.** A strict subset would let every script run
under CPython, but leaves no room for `<=>`, trits or ternary shifts. The
owner chose its own language. Shared scripts keep most of the testing
benefit.

**Trits as truth values.** One three-valued logic type in place of `bool`
is tempting, but every `if` would then have to say what `Zero` does.
Tryst keeps `bool` and `Trit` apart for that reason, and so does this.

## Open questions for the owner

1. Is v1 without `try`/`except` acceptable? It is the omission scripts
   will feel first.
2. Should the measurement start now, or wait until part 2 is under way?

## Left to the builder

- The instruction set and its encoding, and how a call from inside a
  built-in (`sorted`'s key) re-enters the run loop.
- Whether the prompt can share the shell's line editor (`bin/sh/edit.rs`,
  which is Rust) or starts with plain lines.
- The hash function.
