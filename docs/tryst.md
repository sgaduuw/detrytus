# Tryst

Version 0.1, **draft**. This page is stage 1 of the language: what the
first compiler will build and check. Later stages add to it (section
12) and may change it as the compiler meets real programs.

Tryst is detrytus's own systems language: Rust's everyday features and
safety, with balanced ternary as its ground. There is no binary in the
language itself: no `usize`, no byte strings, no bitwise operators. The
compiler checks types, exhaustiveness, initialisation, moves and
borrows itself, and a reference can never be stored, so there are no
lifetimes to write. Its compiler is `detrytus tryst`, sources end in
`.tst`, and compiled code follows the ABI in [`abi.md`](abi.md). The
design and the decisions behind it are in
[`superpowers/specs/2026-12-13-native-language-design.md`](superpowers/specs/2026-12-13-native-language-design.md).

## 1. A program

```rust
struct Tally { below: Word, equal: Word, above: Word }

enum Reading { Missing, Value(Word) }

fn count(inout t: Tally, r: Reading, limit: Word) {
    match r {
        Reading::Missing => {}
        Reading::Value(v) => match v <=> limit {
            Trit::Neg => t.below += 1,
            Trit::Zero => t.equal += 1,
            Trit::Pos => t.above += 1,
        },
    }
}

fn main() -> Word {
    let mut t = Tally { below: 0, equal: 0, above: 0 };
    count(&mut t, Reading::Value(7), 5);
    t.above
}

#[test]
fn counts_each_side() {
    let mut t = Tally { below: 0, equal: 0, above: 0 };
    count(&mut t, Reading::Value(3), 5);
    count(&mut t, Reading::Missing, 5);
    count(&mut t, Reading::Value(5), 5);
    assert_eq(t.below, 1);
    assert_eq(t.equal, 1);
}
```

`count` takes the tally `inout`, so it may change the caller's, and the
call says so with `&mut`. The reading is passed `let`, read only. The
`match` on the `Trit` that `<=>` gives covers all three values and is
one `br3`.

`detrytus tryst tally.tst -o tally.dti` builds an image whose `main`
returns 1; `detrytus run tally.dti` runs it. With `--test` the image
runs the tests instead and prints `test counts_each_side ... ok`
(section 11).

## 2. Lexical structure

- Comments: `//` to the end of the line, and `/* ... */`, which nest.
- Identifiers: an ASCII letter or `_`, then ASCII letters, digits and
  `_`; not a keyword, and not `_` alone, which is the wildcard pattern.
- Integer literals: decimal `42`, hexadecimal `0x2a`, balanced ternary
  `0t+0-` (8), as Trice's. A literal must fit a `Word`.
- Float literals: digits, a point, digits, and optionally `e` and a
  signed decimal exponent: `1.5`, `0.25e-3`. Section 3 says how one
  becomes a `Float`.
- Character literals: `'a'`, `'\n'`, `'𝄞'`: the Unicode code point, a
  `Word`.
- String literals: `"..."`, encoded as section 10 says. Escapes are
  Trice's: `\n`, `\t`, `\0`, `\\`, `\'`, `\"`; any other is an error.
- Keywords: `as break const continue else enum extern false fn for if
  impl in inout let loop match mod mut pub return self sink static
  struct true unsafe use while`.
- Reserved: `async await dyn trait type where`. They name features
  stage 1 does not have (section 12); a program that uses one is
  refused with an error naming the feature.
- Attributes: `#[test]` before a function (section 11), and no other.
  `test` is not a keyword, so it stays usable as a name.

## 3. Types

| Type | Size (trytes) | Values |
|------|---------------|--------|
| `bool` | 1 | `true`, `false` |
| `Trit` | 1 | `Trit::Neg`, `Trit::Zero`, `Trit::Pos` (−1, 0, +1) |
| `Tryte` | 1 | 9 trits, ±9,841 |
| `Word` | 3 | 27 trits, ±3,812,798,742,493 |
| `DWord` | 6 | 54 trits, two words, ±29,074,868,501,520,029,845,195,084 |
| `Float` | 3 | the machine's float (isa.md 7.11) |
| `()` | 0 | the result of a function that gives nothing |
| `[T; N]` | `N` × the size of `T` | `N` a constant `Word` |
| `[T]` | | a slice: a run of `T`s borrowed from an array (section 7) |
| `*const T`, `*mut T` | 3 | a raw pointer; reached only in `unsafe` (section 9) |
| `struct S` | abi.md 1.2 | fields in declaration order |
| `enum E` | abi.md 1.3 | a variant, with its data |

Every integer is signed and there is no `usize`: lengths, indices and
sizes are `Word`s. There is no binary integer type; binary data is
`Word`s handled by builtins (section 9). A `DWord` holds `high × 3²⁷ +
low`, its low word first in memory and in `a0` when it is a result
(abi.md 2.3).

`bool` has two values and is what `if`, `while`, `&&`, `||` and `!`
take and comparisons give. `Trit` is three-valued data, not a truth
value: `if t <=> u` is an error, and a `match` takes it apart.

```rust
struct Point { x: Word, y: Word }
enum Shape {
    Dot,
    Circle(Point, Word),
    Rect { corner: Point, w: Word, h: Word },
}
```

A struct's fields are named; an enum's variant carries nothing, a list
of values, or named fields. Fields are private to the module that
declares them unless marked `pub` (section 6); the variants of an enum
are as visible as the enum.

**Literals take the type expected of them.** An integer literal whose
type is not otherwise fixed is a `Word`. `let t: Tryte = 9841;` is
fine and `9842` there is an error: a literal must fit its type.
A float literal is a `Float`, converted at compile time from its
decimal value to the nearest float, ties toward zero (isa.md 7.11).

**There are no implicit conversions.** A `Word` plus a `Tryte` is an
error; write `w + t as Word`. `as` converts:

- between `Trit`, `Tryte`, `Word` and `DWord`: widening keeps the value,
  narrowing wraps it into the target's range (keeps its low trits), so
  `9842 as Tryte` is −9,841 and `t as Word` for a `Trit` is −1, 0 or +1;
- between `Word` and `Float`, with `fcvt`: a `Word` rounds to the
  nearest float, ties toward zero, and a `Float` truncates toward zero,
  saturating out of range, a NaN giving 0;
- between a raw pointer and `Word` (the address), and between raw
  pointer types.

`bool` converts to nothing: write `if`.

## 4. Expressions

From tightest to loosest. Binary operators group left to right;
comparisons do not chain (`a < b < c` is an error).

| Operators | Meaning |
|-----------|---------|
| `f(x)` `a[i]` `a[i..j]` `s.f` `s.m(x)` | call, index, slice, field, method |
| `-x` `!b` `*p` | negate, not, dereference (`unsafe`) |
| `x as T` | conversion (section 3) |
| `*` `/` `%` | multiply; divide and remainder truncating toward zero (`div`, `rem`) |
| `+` `-` | add, subtract |
| `<<` `>>` | shift by trits: `x << n` is `x × 3ⁿ`, `x >> n` is `x / 3ⁿ` rounded to nearest (`sh`) |
| `&` | tritwise minimum, `tmin`: Kleene AND on a `Trit`, on every trit of an integer |
| `\|` | tritwise maximum, `tmax`: Kleene OR on a `Trit`, on every trit of an integer |
| `<=>` | three-way compare: a `Trit` (`cmp`) |
| `==` `!=` `<` `<=` `>` `>=` | comparison, giving `bool` |
| `&&` | AND on `bool`, skipping its right side when the left is `false` |
| `\|\|` | OR on `bool`, skipping its right side when the left is `true` |
| `=` `+=` `-=` `*=` `/=` `%=` `<<=` `>>=` `&=` `\|=` | assignment, giving `()` |

**Arithmetic wraps.** `+ - * / %` and `<<` on a `Tryte`, `Word` or
`DWord` give a value of the same type, reduced into its range as the
ISA's `wrap` does, so overflow is defined. `/` and `%` by zero trap
(cause +10, isa.md 7.1). Both operands have the same type, and a shift
count is a `Word`.

**Floats** take `+ - * /`, unary `-` and the comparisons. Division by
zero gives an infinity rather than a trap. A comparison with a NaN is
`false`, except `!=`, which is `true`; `<=>` on floats is `fcmp`'s
total order, NaNs included.

`&` and `|` take two integers of one type, two `Trit`s, or two `bool`s
(AND and OR, both sides evaluated). There is no `~` and no `^`: `-x`
already flips every trit, and `tsum` and `tmul` are builtins. `!` takes
a `bool` only; `&&` and `||` take `bool`s only.

`==` and `!=` compare two values of one primitive type, or two raw
pointers; the orderings and `<=>` compare numbers, `Trit`s and floats.
Structs and enums are compared by `match`, or field by field.

**Blocks are expressions.** A block's value is its last expression when
that has no `;`, and `()` otherwise; so are `if`/`else` and `match`.
`fn main() -> Word { 42 }` returns 42. An `if` without an `else` gives
`()`.

**Literals of structured types:** `Point { x: 1, y: 2 }`,
`Shape::Circle(p, 5)`, `Shape::Rect { corner: p, w: 3, h: 4 }`,
`[1, 2, 3]`, and `[0; 9]` (nine zeroes; the count a constant `Word`).
A struct literal in the condition of `if`, `while` or `match` needs
parentheses, as in Rust.

**Indexing is checked.** `a[i]` with `i` outside `0` to `len - 1`, or
`a[i..j]` with `0 ≤ i ≤ j ≤ len` false, panics with `index out of
bounds` (section 9). `a[..j]`, `a[i..]` and `a[..]` leave out an end.
`a.len()` is the length of an array or slice, a `Word`.

`panic(...)`, `return`, `break` and `continue` do not finish, so they
fit where any type is expected.

## 5. Statements

```rust
let x = 3;                 // immutable
let mut n: Word = 0;       // mutable, its type written
let y: Word;               // declared; assigned before it is read
let x = x + 1;             // a new x hides the old one to the block's end
```

A binding lives to the end of its block. Only a `mut` binding is
assigned to, or passed `&mut`. Reading a binding before it is surely
assigned is an error (section 8).

- `if c { ... } else if d { ... } else { ... }`: `c` and `d` are
  `bool`s, and the braces are required.
- `while c { ... }` and `loop { ... }`, left by `break`; `continue`
  starts the next round.
- `for i in a..b { ... }` counts a `Word` `i` from `a` up to `b - 1`.
  Only `Word` ranges are iterated in stage 1.
- `return e;`, or `return;` in a function that gives `()`.
- An expression followed by `;`.

`match` takes its value apart:

```rust
match s {
    Shape::Dot => 0,
    Shape::Circle(_, r) => 3 * r * r,
    Shape::Rect { w, h, .. } => w * h,
}

match n {
    0 => Trit::Zero,
    1..=9 | -9..=-1 => Trit::Neg,
    _ => Trit::Pos,
}
```

Patterns are: a literal (integer, `true`, `false`, a `Trit` value, a
character), a range `a..=b` of constant integers, `_`, a name (which
binds), a variant or struct with patterns for its parts (`..` leaves
out the rest of the fields), and alternatives joined by `|`, which must
bind the same names. Patterns nest.

A `match` must be exhaustive: `bool` needs both values, `Trit` all
three, an enum every variant (with what each carries covered in turn),
and an integer needs `_`, since its values cannot be listed. A missing
case is an error naming it (`Trit::Zero not covered`); an arm no value
can reach is a warning. Arms are tried in order. A `match` on a `Trit`
with its three arms compiles to one `br3`.

## 6. Items and modules

```rust
const N: Word = 243;                    // a constant, computed at compile time
static PRIMES: [Word; 4] = [2, 3, 5, 7]; // immutable data
static mut COUNT: Word = 0;             // reached only in unsafe
pub struct Point { pub x: Word, pub y: Word }

impl Point {
    pub fn origin() -> Point { Point { x: 0, y: 0 } }
    pub fn norm(self) -> Word { builtin::abs(self.x) + builtin::abs(self.y) }
    pub fn shift(inout self, dx: Word) { self.x += dx; }
    pub fn into_x(sink self) -> Word { self.x }
}

extern fn putc(c: Word);                // defined in assembly
```

- `fn name(params) -> T { ... }`; with no `->` it gives `()`. Items may
  be used before they appear.
- `const NAME: T = e;`: `e` is a constant expression (literals,
  constants and operators on them), computed at compile time with the
  same wrapping as at run time.
- `static NAME: T = e;` is data that never changes; `static mut` data
  may, and is read or written only in `unsafe` (section 9). The
  initialiser is a constant expression or a literal of an array,
  struct or enum built from constant expressions.
- `struct` and `enum`, as in section 3.
- `impl Type { fn ... }` gives a struct or enum methods and associated
  functions. A method's first parameter is `self`, `inout self` or
  `sink self`, with the modes of section 7; it is called as
  `p.norm()`, and the receiver is not marked, but `inout self` needs a
  place that could be passed `&mut`. A function without `self` is
  called through the type: `Point::origin()`.
- `extern fn name(params) -> T;` declares a function written in
  assembly, which takes its arguments and gives its result as abi.md
  says. Calling one needs `unsafe`.

**Modules.** Each file is a module. `mod name;` makes the file
`name.tst`, next to the file that says it, the module `name` inside
this one. `use a::b::item;` brings an item into scope by its path from
the root module, the file given to the compiler. An item is private to
its module and the modules inside it unless it is `pub`; an item named
by a path is written `module::item`, `Type::function` or
`Enum::Variant`. Each file is loaded once.

`fn main()`, in the root module, takes no parameters and returns a
`Word`, the program's exit status, or nothing, which exits with 0.
Functions are emitted under their module path joined by `.`
(`num.add`), so listings and the debugger name them; `main` keeps its
own name, and an `extern fn` is the assembly symbol it names.

## 7. Parameters and borrows

A parameter says how the callee holds its argument:

| Mode | Written | The callee | The call writes |
|------|---------|------------|-----------------|
| `let` | `name: T` | reads it; a shared borrow | `f(x)` |
| `inout` | `inout name: T` | reads and changes it; an exclusive borrow | `f(&mut x)` |
| `sink` | `sink name: T` | owns it; the argument moves in | `f(x)` |

A `let` argument of a `Copy` type (section 8) is simply passed by
value. A `let` or `inout` argument of any other type is a borrow of the
caller's place: the callee works on it where it is, and the borrow ends
when the call returns. `&mut place` is written only as an argument for
an `inout` parameter, and the place must be a `mut` binding, an `inout`
parameter, or a field or element of one. A `sink` parameter belongs to
the callee, which may change it.

**References cannot be stored.** There are no reference types. A
borrow exists only as a parameter for the length of a call, or as a
projection held in a local.

**Projections.** A slice of an array (`a[i..j]`) or a field of a
non-`Copy` type (`s.inner`) bound by `let` is a projection: a read-only
view of that place, not a copy. So is a name bound by a pattern to a
non-`Copy` part of the value being matched. A projection is
block-local: it lives at most to the end of the block that made it, and
it cannot be returned, stored in a struct, enum or array, or assigned
to a binding declared outside its block. The error says `a borrow
cannot outlive its block`. Passing `a[i..j]` or a field straight to a
call borrows it for that call, `let` or `&mut`. Functions that return
a projection come with a later stage.

**Exclusivity.** While an `inout` borrow of a place is live, nothing
else may reach that place. A borrow is live for the call it is passed
to, and a projection from where it is made to its last use in its
block. So these are errors:

```rust
swap(&mut a, &mut a);           // the same place twice
f(&mut s, s.x);                 // s.x is part of s, borrowed exclusively
let v = a[0..3];
g(&mut a);                      // v still reads a below
h(v);
```

and these are fine:

```rust
swap(&mut a[0], &mut a[1]);     // constant indices that differ
f(&mut s.x, s.y);               // different fields
let v = a[0..3];
h(v);
g(&mut a);                      // v is no longer used
```

Two places overlap when they start from the same binding and neither
path leaves the other: different fields do not overlap, elements at
different constant indices do not, and any other indices do. Because
every borrow ends within its block, the check never looks beyond one
function.

## 8. Moves

`bool`, `Trit`, `Tryte`, `Word`, `DWord`, `Float`, `()`, raw pointers,
and arrays of these are `Copy`: using one copies it. Every other value,
a struct, an enum, or an array of either, has one owner, and moves:

- to a `sink` parameter;
- into a binding: `let b = a;`, or `b = a;`;
- into a field or element of a literal (`Pair { left: a, right: b }`);
- out of a function, by `return` or a block's last expression.

After a move the binding is moved: reading it is an error that names
the binding and the line of the move, until it is assigned again. The
compiler tracks each local's state, initialised or moved, along every
path, so a value moved in one branch of an `if` or one arm of a `match`
cannot be used after it. A field of a local can be moved out on its
own, to a `sink` parameter, into a literal or out of the function,
leaving the other fields usable; `let f = s.field;` does not move it
but projects it (section 7).

Nothing can be moved out of a borrow: not a `let` or `inout`
parameter, or a part of one, and not a projection. To take ownership,
take the parameter `sink`.

## 9. `unsafe`, builtins and panics

`unsafe { ... }` marks code whose safety the compiler cannot check, and
is needed for:

- dereferencing a raw pointer, `*p`, to read or (through `*mut T`)
  write;
- reading or writing a `static mut`;
- builtins that reach memory, CSRs or the system (`builtin::sys`);
- calling an `extern fn`.

Each `unsafe` block should carry a `// SAFETY:` comment saying why it is
sound, as trylobite's code does; the compiler does not check that.

**Builtins** are `builtin::NAME(...)`. Each is one instruction or a
few, named after it, so [`isa.md`](isa.md) is its manual, as Trice's
builtins are (trice.md section 8). They take and give `Word`s:

| Builtin | Gives |
|---------|-------|
| `abs(x)`, `min(a, b)`, `max(a, b)` | `abs`, `min`, `max` |
| `divr(a, b)`, `remr(a, b)` | division rounded to nearest, and its remainder (7.1) |
| `tmul(a, b)`, `tsum(a, b)`, `tcons(a, b)`, `tany(a, b)`, `tabs(x)` | the named truth tables (7.5) |
| `tlut(a, b, T)` | any two-input trit function; `T` a constant nine-trit table (7.5) |
| `tex(x, pos, len)`, `tins(x, v, pos, len)` | a trit field, and `x` with one replaced; `pos` and `len` constant (7.3) |
| `lzt(x)`, `tzt(x)`, `nzt(x)` | trit counts (7.4) |
| `band(a, b)`, `bor(a, b)`, `bxor(a, b)`, `bsh(a, n)` | binary operations for binary data (7.6) |
| `sys(a0, ...)` | up to six arguments in `a0` onward, `sys`, the result from `a0`; `unsafe` |

The binary operations are builtins, never operators: binary data is a
library's business, and when the ISA drops an instruction a library
changes, not the language.

**Panics abort.** `panic("message")` stops the program. `assert(c)`
panics with `assert failed` when `c` is `false`; `assert_eq(a, b)`
panics with `assert_eq failed` when two values of one primitive type
differ. A failed bounds check panics with `index out of bounds`. A
panic calls `tryst_panic(msg: [Tryte])`, which the start code provides
and which never returns: the bare-machine start code prints
`panicked: ` and the message, and stops the machine with exit status 1.
Nothing is unwound.

## 10. Strings

A string literal is a `[Tryte]` of static data, with no terminator: its
length is the slice's. Each Unicode code point `c` is one tryte or two:

- `c ≤ 9,841` is the one tryte `c`. That covers ASCII, Latin, Greek,
  Cyrillic, Hebrew, Arabic and more.
- Otherwise, with `c' = c − 9,842`, it is two trytes: the lead
  `−(1 + c' / 9,842)`, from −1 to −113, then `c' % 9,842`, from 0 to
  9,841.

```
"aé€𝄞"   is   97, 233, 8364, -12, 966
```

(U+1D11E is 119,070, so `c'` is 109,228: 11 × 9,842 and 966 more.)

A negative tryte is always a lead and the tryte after a lead is never
negative, so tryte `i` of a string `s` starts a character exactly when
`i == 0` or `s[i - 1] >= 0`. A string is indexed and sliced by tryte
position, like any slice. Text crossing to a byte-based world
(UTF-8 on a network, in a file format) is converted at that edge.

## 11. Tests

```rust
#[test]
fn adds() {
    assert_eq(1 + 1, 2);
}
```

A test is a function marked `#[test]`, with no parameters and no
result. A normal build checks tests and leaves them out.
`detrytus tryst FILE --test` builds an image whose start runs every
test in source order (a module's tests where its `mod` item stands),
printing `test NAME ... ` before each and `ok` after it on the console,
then exits with 0. `NAME` is the test's path from the root module
(`num::adds`), or its name alone in the root. A test that panics prints
`panicked: MSG` and the image exits with 1: a panic aborts, so the
first failure ends the run.

```
test adds ... ok
test num::wraps ... panicked: assert_eq failed
```

`detrytus run` runs the image.

## 12. What stage 1 does not have yet

These are refused with an error that names them (and the stage that
brings them, where one is planned), never approximated:

- traits and generics, with what comes with them (`where`, `type`)
  (stage 2);
- `Option`, `Result` and `?` as part of the language (stage 2); a
  program may declare its own enums meanwhile;
- functions that return a projection (stage 2);
- closures and iterators, so `for` runs only over `Word` ranges
  (stage 3);
- the heap: `Vec`, `String`, `Box` (stage 3), and destructors, `Drop`
  (stage 2 reads the moved states section 8 tracks);
- tuples other than `()`, `match` guards, function pointers, and taking
  the address of a place;
- methods on primitives such as `checked_add`.

Some are not planned at all: lifetimes, `dyn`, `async` and `await`,
unions and macros. CONTEXT.md and the design say why.
