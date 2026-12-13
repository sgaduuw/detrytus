# Tryst

Version 0.2, **draft**. This page is stage 1 of the language: what the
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
    count(inout t, Reading::Value(7), 5);
    t.above
}

#[test]
fn counts_each_side() {
    let mut t = Tally { below: 0, equal: 0, above: 0 };
    count(inout t, Reading::Value(3), 5);
    count(inout t, Reading::Missing, 5);
    count(inout t, Reading::Value(5), 5);
    assert_eq(t.below, 1);
    assert_eq(t.equal, 1);
}
```

`count` takes the tally `inout`, so it may change the caller's, and the
call says so with `inout`. The reading is passed `let`, read only. The
`match` on the `Trit` that `<=>` gives covers all three values and is
one `br3`.

`detrytus tryst tally.tst -o tally.dti` builds an image whose `main`
returns 1; `detrytus run tally.dti` runs it. A test build (section 11)
runs the tests instead and prints `test counts_each_side ... ok`.

## 2. Lexical structure

- Comments: `//` to the end of the line, and `/* ... */`, which nest.
- Identifiers: an ASCII letter or `_`, then ASCII letters, digits and
  `_`; not a keyword, and not `_` alone, which is the wildcard pattern.
  As in Trice, an identifier may not be a register name (`a0`, `sp`,
  `zero`), since a root item's name is its assembly symbol (section 6).
  `builtin` names the builtins (section 9) and may not name an item or
  a module.
- Integer literals: decimal `42`, hexadecimal `0x2a`, balanced ternary
  `0t+0-` (8), as Trice's. A literal takes the integer type expected of
  it, else `Word`, and must fit that type: within ±9,841 for a `Tryte`,
  ±3,812,798,742,493 for a `Word` and
  ±29,074,868,501,520,029,845,195,084 for a `DWord`, so a `DWord`
  literal may be past a word. None may be past a `DWord`.
- Float literals: digits, a point, digits, and optionally `e` and a
  signed decimal exponent: `1.5`, `0.25e-3`. Section 3 says how one
  becomes a `Float`; an exponent too large to read is an error.
- Character literals: `'a'`, `'\n'`, `'𝄞'`: the Unicode code point.
  Like an integer literal it takes the integer type expected of it and
  must fit it, so `s[i] == 'a'` compares two `Tryte`s; with none
  expected it is a `Word`.
- String literals: `"..."`, encoded as section 10 says. Escapes are
  Trice's: `\n`, `\t`, `\0`, `\\`, `\'`, `\"`; any other is an error.
- Keywords: `as break const continue else enum extern false fn for if
  impl in inout let loop match mod mut pub return self sink static
  struct true unsafe use while`.
- Reserved: `async await dyn from trait type where`. They name features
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
| `[T]` | 6 | a slice: a run of `T`s borrowed from an array, held as its address and its length in elements (abi.md 1.1; section 7) |
| `*const T`, `*mut T` | 3 | a raw pointer; reached only in `unsafe` (section 9) |
| `struct S` | abi.md 1.2 | fields in declaration order |
| `enum E` | abi.md 1.3 | a variant, with its data |

Every integer is signed and there is no `usize`: lengths, indices and
sizes are `Word`s. There is no binary integer type; binary data is
`Word`s handled by builtins (section 9). A `DWord` holds `high × 3²⁷ +
low` in two words, low first (abi.md 1.1).

A slice type `[T]` appears in only three places: as the type of a
`let` or `inout` parameter, as a local bound by `let` to a slice
expression or a string literal (section 7), and as the type of a
string literal itself (section 10). It is never a field, a function's
result, a `static`, a `sink` parameter or an array's element, and a
slice cannot be copied out of the block that made it.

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

From tightest to loosest. The arithmetic, shift and logical operators
group left to right. Comparisons, ranges and assignments do not chain:
`a < b < c`, `a..b..c` and `a = b = c` are errors.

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
| `a..b` `a..` `..b` `..` | a range of `Word`s, only in a slice index and a `for` (section 5) |
| `=` `+=` `-=` `*=` `/=` `%=` `<<=` `>>=` `&=` `\|=` | assignment, giving `()` |

**Arithmetic wraps.** `+ - * / %` and `<<` on a `Tryte`, `Word` or
`DWord` give a value of the same type, reduced into its range as the
ISA's `wrap` does, so overflow is defined. `/` and `%` by zero trap
(cause +10, isa.md 7.1). Both operands have the same type, and a shift
count is a `Word`. A negative count shifts the other way, and a count
of the type's width or more (9 trits for a `Tryte`, 27 for a `Word`, 54
for a `DWord`) gives 0 (isa.md 7.3).

**Floats** take `+ - * /`, unary `-` and the comparisons. Division by
zero does not trap: a nonzero value over zero is an infinity, and
`0.0 / 0.0` is a NaN (isa.md 7.11). A comparison with a NaN is
`false`, except `!=`, which is `true`; `<=>` on floats is `fcmp`'s
total order, NaNs included. Square root, `fma`, `fmin`, `fmax`,
`fclass`, rounding to the nearest `Word` and a float's trits are
builtins (section 9).

`&` and `|` take two integers of one type or two `Trit`s; on `bool`s
they are refused, with an error pointing to `&&` and `||`, since Kleene
logic belongs to `Trit`. There is no `~` and no `^`: `-x`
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

A binding lives to the end of its block. Reading a binding before it is
surely assigned is an error (section 8).

**Mutable places.** Only a mutable place is assigned to (`=`, `+=` and
the rest) or passed `inout`. A mutable place is a `let mut` local, an
`inout` parameter, a `sink mut` parameter, any binding made by
matching an `inout` place (section 5), or a field or element of one;
in `unsafe`, also `*p` for a `*mut T` and a `static mut`. A `let`
parameter, a `sink` parameter without `mut`, a binding made by
matching a `let` place, and a slice bound by `let` are not.

A `let` without `mut` and without a value, `let y: Word;`, may still be
given its value by a plain `=`, once on every path before it is read
(section 8), as in Rust. It is not otherwise a mutable place: `y += 1`
and `inout y` need `let mut`.

- `if c { ... } else if d { ... } else { ... }`: `c` and `d` are
  `bool`s, and the braces are required.
- `while c { ... }` and `loop { ... }`, left by `break`; `continue`
  starts the next round. A `break` or `continue` in a `while`'s
  condition, outside a loop of its own there, is an error, as in Rust:
  which loop it would leave is not plain.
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

let digits = match n {
    0 => 0,
    1..=9 | -9..=-1 => 1,
    _ => 2,                // two or more
};
```

An arm is `pattern => expression`, and arms are separated by commas;
the comma after an arm whose expression is a block may be left out.

Patterns are: a literal (integer, `true`, `false`, a `Trit` value, a
character), a range `a..=b` of constant integers, `_`, a name (which
binds), a variant or struct with patterns for its parts (`..` leaves
out the rest of the fields), and alternatives joined by `|`, which must
bind the same names. Patterns nest.

**What a binding gets.** Matching an owned local or `sink` parameter
moves the non-`Copy` parts a pattern names into its bindings, as `let`
does (section 8), and copies the `Copy` parts. Matching a borrowed
place (a `let` or `inout` parameter, a part of one, or an element of a
slice) cannot move out of it, and its bindings are projections
(section 7), alive at most to the end of their arm:

- from an `inout` place, every binding, `Copy` or not, is an exclusive
  projection of the part it names, and writing to it writes that part,
  so no write is lost;
- from a `let` place, a binding to a non-`Copy` part is a read-only
  projection, and a binding to a `Copy` part is a copy (which, being
  read-only too, behaves the same).

```rust
fn bump(inout s: Point) {
    match s {
        Point { x, .. } => x += 1,     // changes the caller's s.x
    }
}
```

A `match` must be exhaustive: `bool` needs both values, `Trit` all
three, an enum every variant (with what each carries covered in turn),
and an integer needs `_`, a binding, or ranges that together cover
every value of its type, since its values cannot be listed. A missing
case is an error naming it (`Trit::Zero not covered`); an arm no value
can reach is a warning. Arms are tried in order. A `match` on a `Trit`
with its three arms compiles to one `br3`, which reaches 3,280 words
either way (isa.md 7.10): an arm further off fails to assemble, with an
error naming the match's file and line. Move a long arm into a function.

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
  same wrapping as at run time. `T` is `bool`, `Trit`, an integer type
  or `Float`; a `Float` constant is a float literal or its negation,
  since stage 1 computes no floats at compile time.
- `static NAME: T = e;` is data that never changes; `static mut` data
  may, and is read or written only in `unsafe` (section 9). The
  initialiser is a constant expression or a literal of an array,
  struct or enum built from constant expressions.
- `struct` and `enum`, as in section 3.
- `impl Type { fn ... }` gives a struct or enum methods and associated
  functions. A method's first parameter is `self`, `inout self`,
  `sink self` or `sink mut self`, with the modes of section 7; it is
  called as `p.norm()`, and the receiver is not marked, but `inout self`
  needs a mutable place (section 5). A function without `self` is
  called through the type: `Point::origin()`.
- `extern fn name(params) -> T;` declares a function written in
  assembly. Calling one needs `unsafe`. Its arguments and result follow
  abi.md exactly: a struct, enum or array argument, `let` or `sink`, is
  a pointer to a copy the caller makes (abi.md 2.2), an `inout`
  argument is the address of the caller's place, and a slice is its
  address and length.

**Modules.** Each file is a module. `mod name;` makes the file
`name.tst`, next to the file that says it, the module `name` inside
this one. `use a::b::item;` brings an item into scope by its path from
the root module, the file given to the compiler. An item is private to
its module and the modules inside it unless it is `pub`; an item named
by a path is written `module::item`, `Type::function` or
`Enum::Variant`. Each file is loaded once.

`fn main()`, in the root module, takes no parameters and returns a
`Word`, the program's exit status, or nothing, which exits with 0.

**Symbols.** Functions are emitted under their module path joined by
`.` (`num.add`), so listings and the debugger name them, and methods
and associated functions under their type's path (`num.Big.add`); an
item of the root module has its name alone (`main`, `Point.norm`). An
`extern fn` is the assembly symbol it names, and the start code
provides `_start`, `putc` and `tryst_panic` (section 9). Those three
names are taken: a root item named `_start`, `putc` or `tryst_panic`
is an error, unless it is an `extern fn` declaring the start code's
own. Two items that would have the same symbol, such as two root items
of one name, are an error naming both.

## 7. Parameters and borrows

A parameter says how the callee holds its argument:

| Mode | Written | The callee | The call writes |
|------|---------|------------|-----------------|
| `let` | `name: T` | reads it; a shared borrow | `f(x)` |
| `inout` | `inout name: T` | reads and changes it; an exclusive borrow | `f(inout x)` |
| `sink` | `sink name: T` | owns it; the argument moves in | `f(x)` |

A `let` argument of a `Copy` primitive or raw pointer (section 8) is
simply passed by value. A `let` or `inout` argument of any other type,
a `Copy` array included, is a borrow of the
caller's place: between Tryst functions the callee works on it where
it is, given its address, and the borrow ends when the call returns.
(An `extern fn` gets abi.md's copy instead, section 6.) `inout place`
is written only as an argument for an `inout` parameter, and the place
must be a mutable place (section 5). An `inout` slice parameter
(`inout s: [T]`) lets the callee change the elements it views, not the
slice itself: `s` cannot be made to view other elements. A `sink` parameter belongs to the
callee; written `sink mut name: T`, the callee may also change it.

An argument that is not a place, such as `Reading::Value(7)` or the
result of a call, is put in a temporary that lives until the call
returns, and a `let` parameter borrows that.

**References cannot be stored.** There are no reference types. A
borrow exists only as a parameter for the length of a call, or as a
projection held in a local.

**Projections.** Stage 1 has two kinds of projection, a borrow held
in a local rather than a parameter:

- a slice expression bound by `let`: `let v = a[i..j];` (or `a[..]`,
  of an array or of a slice) is a read-only view of those elements,
  not a copy;
- a binding made by a pattern matching a borrowed place (section 5):
  every binding from an `inout` place, exclusive and writing through,
  and a binding to a non-`Copy` part of a `let` place, read-only.

A projection is block-local: it lives at most to the end of the block
(or `match` arm) that made it, and it cannot be returned, stored in a
struct, enum or array, or assigned to a binding declared outside its
block. The error says `a borrow cannot outlive its block`. Passing
`a[i..j]` straight to a call borrows it for that call, `let` or
`inout`, as passing a field does. A field bound by `let`, `let f =
s.inner;`, is not a projection: it is copied or moved (section 8).
Functions that return a projection come with a later stage.

**Exclusivity.** While an `inout` borrow of a place is live, nothing
else may reach that place. A borrow is live for the call it is passed
to, and a projection from where it is made to its last use in its
block. So these are errors:

```rust
swap(inout a, inout a);           // the same place twice
f(inout s, s.x);                 // s.x is part of s, borrowed exclusively
let v = a[0..3];
g(inout a);                      // v still reads a below
h(v);
```

and these are fine:

```rust
swap(inout a[0], inout a[1]);     // constant indices that differ
f(inout s.x, s.y);               // different fields
let v = a[0..3];
h(v);
g(inout a);                      // v is no longer used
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
cannot be used after it. A field of an owned local or `sink` parameter
can be moved out on its own, by `let f = s.field;` or any of the moves above, leaving the
other fields usable and `s` as a whole unusable until it is assigned
again. Matching an owned local or `sink` parameter moves the parts its
bindings name in the same way (section 5).

Nothing can be moved out of a borrow: not a `let` or `inout`
parameter, or a part of one, and not a projection. `let f = p.field;`
on a `let` parameter `p` is therefore an error when the field is not
`Copy`. To take ownership, take the parameter `sink`; to read a part
of a borrowed value, match on it (section 5) or pass the field
straight to a call.

Nothing that is not `Copy` can be moved out of an element of an array
or slice either, `a[i]` or a field of one, as in Rust: the index is
known only at run time, so the compiler could not track which element
is gone. Match on the element, whose bindings are then projections, or
pass it to a `let` parameter.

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
builtins are (trice.md section 8). Each has one signature; none is
overloaded. Those for integers and trits take and give `Word`s:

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

The float builtins round to nearest (7.11):

| Builtin | Gives |
|---------|-------|
| `fsqrt(x: Float) -> Float` | `fsqrt` |
| `fma(a: Float, b: Float, c: Float) -> Float` | `fma`: `a × b + c`, rounded once |
| `fmin(a: Float, b: Float) -> Float`, `fmax(a: Float, b: Float) -> Float` | `fmin`, `fmax`: a NaN operand is ignored |
| `fclass(x: Float) -> Word` | `fclass`'s class code |
| `fround(x: Float) -> Word` | `fcvt.i.f`: the nearest `Word`, ties toward zero, saturating; a NaN gives 0 |
| `trits(x: Float) -> Word`, `float(w: Word) -> Float` | the same 27 trits read as the other type |

`trits` and `float` emit no instruction: a `Float` is a word, and every
word is some float, so neither needs `unsafe`. They differ from `as`,
which converts the value: `1.0 as Word` is 1, `builtin::trits(1.0)` is
3^20, the word that encodes 1.0. Likewise `x as Word` truncates toward
zero, where `builtin::fround(x)` rounds to nearest.

The binary operations are builtins, never operators: binary data is a
library's business, and when the ISA drops an instruction a library
changes, not the language.

**Panics abort.** `panic("message")` stops the program. `assert(c)`
panics with `assert failed` when `c` is `false`; `assert_eq(a, b)`
panics with `assert_eq failed` when two values of one primitive type
differ. A failed bounds check panics with `index out of bounds`. A
panic calls `tryst_panic(msg: [Tryte])`, which the start code provides
and which never returns: the bare-machine start code prints
`panicked: ` and the message and ends the line with a newline, then
stops the machine with exit status 1. Nothing is unwound.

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
position, like any slice; stage 1 does not check that a slice of a
string starts or ends on a character, which comes with the string
type (stage 3). Text crossing to a byte-based world (UTF-8 on a
network, in a file format) is converted at that edge.

A string literal is a slice like any other (section 3): it may be
passed to a `[Tryte]` parameter or bound by `let`, and is block-local
in the same way, though its trytes are static data.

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

A program that uses one of these is refused with an error that names
it (and the stage that brings it, where one is planned), never
approximated:

- traits and generics, with what comes with them (`where`, `type`)
  (stage 2);
- `Option`, `Result` and `?` as part of the language (stage 2); a
  program may declare its own enums meanwhile;
- functions that return a projection (stage 2);
- closures and iterators, so `for` runs only over `Word` ranges
  (stage 3);
- destructors, `Drop` (stage 2), which will read the moved states
  section 8 tracks;
- overflow traps in test builds (stage 2): until then arithmetic wraps
  in every build;
- user `Copy` types and `#[derive]`: in stage 1 only the types section
  8 lists are `Copy`;
- the heap: `Vec`, `String`, `Box` (stage 3), and with the string
  type, checked character boundaries (stage 3);
- tuples other than `()`, `match` guards, function pointers, and taking
  the address of a place;
- a raw pointer to a slice, `*const [T]`;
- methods on primitives such as `checked_add`;
- macros: whether `macro_rules!`-style macros come at all is a later
  decision.

Some are not planned at all: lifetimes, `dyn`, `async` and `await`,
unions and procedural macros. The design says why.

The compiler refuses an expression nested deeper than 1,000 levels,
a limit of this compiler and not of the language (detrytus #164).

### 12.1 Syntax already fixed for later stages

Tryst prefers words to sigils and gives each symbol one meaning (the
owner, 2026-12-13). So, for what later stages bring:

- **No `&` in types or signatures.** A parameter is a borrow by
  default; `inout` and `sink` say the other modes. `&` is only `tmin`.
- **Generics take square brackets:** `Option[V]`, `fn get[Q](...)`,
  `struct Map[K, V]`. `<` and `>` are only comparisons. Indexing keeps
  `a[i]`; a generic's brackets follow a type or a function's name.
- **A function that returns a projection says which parameter it
  borrows from,** with `from`, in place of lifetimes:

  ```
  fn get[Q](self, key: Q) -> Option[V] from self
  ```

  The result is a block-local borrow of `self` (section 7): shared if
  `self` is `let`, exclusive if `inout`.
- **An `inout` argument is written `inout x`** at the call, as stage 1
  already does.
