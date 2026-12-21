# Tryst

Version 0.4, **draft**. Sections 1 to 11 are stage 1 of the language,
and sections 13 to 23 are stage 2: generics, traits, tuples, `Option`,
`Result` and `?`, projections that are returned, methods on primitives,
overflow traps in test builds, atomics and a thread-safety rule. The
compiler builds and checks both. Section 12 says what is still
missing. Later stages add to the language and may change it as the
compiler meets real programs.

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
  `Self` names the type an `impl` or a trait is for (sections 13 and
  14).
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
- Keywords: `as break const continue else enum extern false fn for from
  if impl in inout let loop match mod mut pub return self sink static
  struct trait true type unsafe use where while`. (`from`, `trait`,
  `type` and `where` were reserved in stage 1.)
- Reserved: `async await dyn`. They name features the language does not
  have (section 12); a program that uses one is refused with an error
  naming the feature.
- Attributes: `#[test]` before a function (section 11) and
  `#[derive(...)]` before a struct or enum (section 15), and no other.
  `test` and `derive` are not keywords, so they stay usable as names.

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
| `(T, U)` | abi.md 1.2 | a tuple, laid out as a struct of the same fields (section 16) |
| `struct S` | abi.md 1.2 | fields in declaration order |
| `enum E` | abi.md 1.3 | a variant, with its data |
| `S[A, B]`, `E[A]` | as `S` and `E` | a generic struct or enum with its type arguments (section 13) |

Every integer is signed and there is no `usize`: lengths, indices and
sizes are `Word`s. There is no binary integer type; binary data is
`Word`s handled by builtins (section 9). A `DWord` holds `high × 3²⁷ +
low` in two words, low first (abi.md 1.1).

A slice type `[T]` appears in only four places: as the type of a
`let` or `inout` parameter, as a local bound by `let` to a slice
expression, a string literal or a call of a function that returns a
projection (sections 7 and 19), as the type of a
string literal itself (section 10), and as the result of a function
that says which parameter it borrows from (`from`, section 19). It is
never a field, a tuple element, a type argument, any other function's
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
| `f(x)` `a[i]` `a[i..j]` `s.f` `s.m(x)` `t.0` `e?` | call, index, slice, field, method, tuple element, early return (section 18) |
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
ISA's `wrap` does, so overflow is defined. (A test build traps on
`+ - *` instead, section 21.) `/` and `%` by zero trap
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
Structs and enums are compared by `match`, or field by field, unless
they derive `Eq` and `Ord` (section 15), which gives them `==`, `!=`,
the orderings and `<=>`; a tuple has them when its elements do
(section 16).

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
  Only `Word` ranges are iterated, until iterators come (section 12).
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
- `const NAME: T = e;`: `e` is a constant expression (literals, other
  constants, `Trit` values, and operators and `as` on them), computed at
  compile time with the same wrapping as at run time. `T` is `bool`,
  `Trit`, an integer type or `Float`; a `Float` constant is a float
  literal or its negation, since the compiler computes no floats at
  compile time. A `const` never calls a `const fn` (section 22): one
  gives a struct or enum, which no `const` holds.
- `static NAME: T = e;` is data that never changes; `static mut` data
  may, and is read or written only in `unsafe` (section 9). The
  initialiser is a constant expression, a raw pointer made from one
  (`0 as *mut Word`), a call of a `const fn` with constant arguments,
  or a literal of an array, struct or enum built from these. A tuple
  literal is not one yet (section 12).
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
slice itself: `s` cannot be made to view other elements. A `sink`
parameter belongs to the callee; written `sink mut name: T`, the callee
may also change it.

An argument that is not a place, such as `Reading::Value(7)` or the
result of a call, is put in a temporary, and a `let` parameter borrows
that. The temporary lives until the outermost call of its statement
returns, so a view of one passed straight to a call lasts as long as
that call: `two(mk(1).words(), mk(50).words())` reads both (section
19). Bound by `let`, `let w = mk(1).words();`, the view would outlive
its temporary, and is an error that asks for the value in a local
first.

**References cannot be stored.** There are no reference types. A
borrow exists only as a parameter for the length of a call, or as a
projection held in a local.

**Projections.** A projection is a borrow held in a local rather than
a parameter. There are three kinds:

- a slice expression bound by `let`: `let v = a[i..j];` (or `a[..]`,
  of an array or of a slice) is a read-only view of those elements,
  not a copy;
- a call of a function that returns a projection of one of its
  arguments (section 19), bound by `let`: the same view, shared or
  exclusive as the function's `from` parameter is;
- a binding made by a pattern matching a borrowed place (section 5):
  every binding from an `inout` place, exclusive and writing through,
  and a binding to a non-`Copy` part of a `let` place, read-only.

A projection is block-local: it lives at most to the end of the block
(or `match` arm) that made it, and it cannot be returned, stored in a
struct, enum, tuple or array, or assigned to a binding declared outside
its block. The error says `a borrow cannot outlive its block`. Passing
`a[i..j]` straight to a call borrows it for that call, `let` or
`inout`, as passing a field does. A field bound by `let`, `let f =
s.inner;`, is not a projection: it is copied or moved (section 8).
A function may return a projection of one of its parameters, when it
says so with `from` (section 19).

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
and arrays of these are `Copy`: using one copies it, and so are tuples
of `Copy` elements (section 16) and a struct or enum that derives
`Copy` (section 15). Every other value, a struct, an enum, a tuple or
an array of them, has one owner, and moves:

- to a `sink` parameter;
- into a binding: `let b = a;`, or `b = a;`;
- into a field or element of a literal (`Pair { left: a, right: b }`);
- out of a function, by `return` or a block's last expression.

After a move the binding is moved: reading it is an error that names
the binding and the line of the move, until it is assigned again. The
compiler tracks each local's state, initialised or moved, along every
path, so a value moved in one branch of an `if` or one arm of a `match`
cannot be used after it. A field of an owned local or `sink` parameter
can be moved out on its own, by `let f = s.field;` or any of the moves
above, leaving the other fields usable and `s` as a whole unusable
until it is assigned again. Matching an owned local or `sink`
parameter moves the parts its bindings name in the same way (section
5).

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
- calling an `extern fn`;
- taking the address of a place, `builtin::addr` and `addr_mut`, and the
  atomic builtins (section 22).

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

**The bare machine's memory.** A program built for the bare machine
lays out RAM ([`platform.md`](platform.md), Memory map) from the bottom
up:

| Pages | Holds |
|-------|-------|
| 0 | the boot page: the reset code, which checks the RAM, sets `sp` and jumps to `_start` |
| 1 to 243 | the stack, 1,594,323 words, from the top of page 243 down |
| from 244 | the statics whose initialiser is all zeros, in item order |
| after them | the start code, the functions, then the other statics and the data the code names |

A static of zeros (`[0; N]`, a struct or array of them, an enum's first
variant, `Trit::Zero`, `0.0`) is reserved, not stored: RAM starts zero,
so the image holds none of it and the compiler gives its symbol an
address with `.equ`. A program can thus hold a large table in a small
image. Only an initialiser written as zeros counts: `false` is −1
(abi.md 1.1), so a static of `false` is stored, and so are zeros behind
a `const fn` (`UnsafeCell::new([0; N])`), in full. A reserved static
has no label, so the debugger's `where` shows its addresses unnamed;
its name still works in the debugger's expressions.

**RAM.** A program needs every RAM page up to the one holding the last
tryte of its image: at least 244 (the stack's 243 and the program's
first), more with its statics of zeros and its size. `detrytus run`
gives 59,049 by default. The reset code, on the boot page that every
machine has, reads the RAM size register first; with too few pages it
prints `this program needs N pages of RAM` and powers off with exit
status 1, as nothing past the RAM was loaded.

The stack sits below everything else so that the machine itself guards
it. A program runs in ring +1, which is never translated (isa.md 9.5),
so no page can be left unmapped beneath the stack; the boot page under
page 1 refuses stores instead. A stack that outgrows its 243 pages
stores into the boot page, and the machine stops there with an access
fault (cause +3), before anything is written over the program, its
data or the device pages below the boot page. A frame of a page or more
could step over the boot page in one move, so the back end probes it
before `sp` moves: a store to the word just below `sp`, then one a page
lower at a time, top down, then one at the frame's bottom. The guard
rests on three facts: a frame under a page stores its first save (`ra`,
or in a leaf its first saved register) within a word of its caller's
`sp`; a larger frame's first probe is within a word of `sp` too, with no
two stores more than a page apart after it; and a call's stack
arguments are stored top down, the first within a word of the caller's
`sp`. So a store lands within a word of every `sp` the stack
reaches, and the stack cannot pass the boot page without storing into
it, even under a caller whose own locals, not yet written, leave its
lowest store most of a page above `sp`. The probes cost one instruction
per page of the frame, and one more; a smaller frame has none.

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

`detrytus run` runs the image. A test build also traps arithmetic
overflow (section 21).

## 12. What is still missing

A program that uses one of these is refused, never approximated. The
error has one form, `WHAT is not supported yet (WHEN)`, where `WHEN`
is the stage that brings it or, where the design names no stage, what
it waits on: `a closure is not supported yet (stage 3)`. A closure, a
match guard, `Drop`, `Send`, a `Sync` bound, `Vec`, `Box`, `String`, an
operator trait, a macro, another crate, a type alias and a function
pointer type are refused in that form; the rest, `for` over anything
but a range, a call of something that is not a function, a pointer to
a slice and a tuple in a `static`, are refused in words of their own,
as each item says. A name is refused only when the program leaves it
unknown: a program's own `Vec` or `Add` is its own, as with the
prelude's names (section 17).

- closures and iterators, so `for` runs only over `Word` ranges
  (stage 3): a closure, `|x| ..`, is refused in that form, and a `for`
  over anything but a range says iterators come with stage 3;
- destructors, `Drop` (stage 3, with the heap), which will read the
  moved states section 8 tracks;
- the heap: `Vec`, `String` and `Box` (stage 3), each refused as
  needing the heap, and with the string type, checked character
  boundaries (stage 3);
- `Send`, and with it moving a value into another thread (stage 3, with
  closures and `spawn`), and a bound that names `Sync`, `T: Sync`
  (stage 3); stage 2's thread-safety rule is `Sync` for statics alone
  (section 23);
- operator traits (stage 3): `+` and the other operators stay on
  primitives, and a library type gets methods (`add`, `band`). `Add`,
  `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not`, `Shl`, `Shr`, `BitAnd`,
  `BitOr`, `Index`, `IndexMut` and the `Assign` forms of the binary
  ones are refused naming the trait. A hand-written `Eq`, `Ord`, `Copy`
  or `Clone` is refused for the same reason, with an error that points
  to `#[derive]` (section 15);
- `match` guards, `x if c => ..` (stage 3);
- macros, a call `m!(..)` or `macro_rules!`: whether they come at all
  is a later decision, and the error says so;
- one crate using another: `use` reaches the program's own modules and
  the prelude (section 17), and nothing else, until a second crate
  moves. A `use` whose first name the root module does not have, `use
  std::mem;`, is refused as perhaps another crate's, and so is a path
  in code or a type that starts at `std`, `core` or `alloc`, and
  `extern crate foo;`. A path that starts at `prelude` is refused as
  well: the prelude's names are in scope without one;
- type aliases, `type Slot = Word;`, with no stage planned, refused in
  the form: write the type itself, or a struct of one field where a
  name of its own matters;
- function pointers, with no stage planned: a type `fn(Word) -> Word`
  is refused in the form, and calling a value that is not a function
  says function pointers are not supported yet;
- a raw pointer to a slice, `*const [T]`, refused naming it, with no
  stage planned;
- a tuple literal in a `static`'s initialiser (section 6), refused as
  not a constant expression.

Some are not planned at all: lifetimes, `dyn`, `async` and `await`,
unions and procedural macros. The design says why. `dyn`, `async` and
`await` are reserved words (section 2), and using one says it is not
planned for Tryst. `&x` and `&mut x` are not Tryst either (section
12.1): the error points to `inout x` for an argument, and to
`builtin::addr` and `addr_mut` for an address (section 22).

What stage 1 listed as missing and stage 2 brings: generics, traits,
`where` and `type` (sections 13 and 14); `Option`, `Result` and `?`
(sections 17 and 18); `if let` and `while let` (section 18); functions
that return a projection (section 19); user `Copy` types and `#[derive]`
(section 15); tuples (section 16); methods on primitives such as
`checked_add` (section 20); overflow traps in test builds (section 21);
and taking the address of a place (section 22).

The compiler refuses an expression nested deeper than 1,000 levels,
a limit of this compiler and not of the language (detrytus #164). It
also refuses a chain of generic instantiations deeper than 64, and an
instance whose type arguments come to more than 65,536 parts (section
13).

### 12.1 Syntax fixed in stage 1, carried out in stage 2

Tryst prefers words to sigils and gives each symbol one meaning (the
owner, 2026-12-13). So:

- **No `&` in types or signatures.** A parameter is a borrow by
  default; `inout` and `sink` say the other modes. `&` is only `tmin`.
- **Generics take square brackets:** `Option[V]`, `fn get[Q](...)`,
  `struct Map[K, V]`. `<` and `>` are only comparisons. Indexing keeps
  `a[i]`; a generic's brackets follow a type or a function's name
  (section 13).
- **A function that returns a projection says which parameter it
  borrows from,** with `from`, in place of lifetimes:

  ```
  fn words(self) -> [Word] from self
  ```

  The result is a block-local borrow of `self` (section 7): shared if
  `self` is `let`, exclusive if `inout` (section 19).
- **An `inout` argument is written `inout x`** at the call, as stage 1
  already does.

## 13. Generics

Functions, structs, enums and `impl`s take type parameters in square
brackets, with bounds written inline or in a `where` clause:

```rust
fn max[T: Ord + Copy](a: T, b: T) -> T {
    if a < b { b } else { a }
}

struct Pair[A, B] { first: A, second: B }

enum Option[T] { None, Some(T) }

impl[T] Pair[T, T] {
    fn swapped(self) -> Pair[T, T] where T: Copy {
        Pair { first: self.second, second: self.first }
    }
}

fn biggest[T](a: T, b: T, c: T) -> T where T: Ord + Copy {
    max(max(a, b), c)
}

fn main() -> Word {
    let p = Pair { first: 3, second: 9 };
    let a = max(p.first, p.second);          // T is inferred: Word
    let b = max[Tryte](1, 2) as Word;        // or given
    let n: Option[Word] = Option[Word]::None;
    a + b + biggest(1, 5, 2)
}
```

**Parameters.** `fn f[T, U](...)`, `struct S[A, B] { .. }`, `enum E[T] {
.. }` and `impl[T] S[T, T] { .. }` declare type parameters. An `impl`
repeats its parameters because it is itself generic, and its methods
may add their own: `fn map_to[U](self) -> ..`. A bound is `T: A + B`,
and `where T: A + B, U: C` says the same after the signature, on a
function, an `impl` or a method.

**Arguments** are inferred from the call's arguments and the type
expected of its result; `f[Word](x)` and `Option[Word]::None` give them
explicitly. A call whose arguments leave a parameter open is an error
naming the parameter, and so is one that gives the wrong number. There
is no default for a parameter.

**What a body may do with `T`.** A generic body is checked once, as
written, against its bounds, not once per instantiation: it may use
exactly what the bounds give it (`==` and `!=` from `Eq`, the orderings
and `<=>` from `Ord`, copying from `Copy`, `.clone()` from `Clone`, and
the methods of the traits it names, section 14). An `Ord` bound gives
`Eq` too, and a `Copy` bound gives `Clone`. A `T` with no `Copy`
bound is moved like a struct (section 8), so `max` above names `Copy`:
returning `b` out of a borrowed parameter needs it. Using more than the
bounds allow is an error at the use, naming the parameter and the
missing bound.

**What `T` may be.** Any type that is not a borrow. A slice type is a
borrow (section 7), so `Option[[Word]]`, `Pair[[Word], Word]` and a
call of `max` on slices are errors saying a borrow cannot be a type
argument. That is what keeps the rule that a reference cannot be stored
(section 7), and it applies to every generic, including `Some(x)` where
`x` is a projection.

**Instantiation.** The compiler emits one function, struct layout or
enum layout per set of type arguments the program uses, and names it
under a symbol of the compiler's own spelling, which is always a legal
assembly symbol and which this document does not fix (`max$Word` is
one); an instantiated function is an ordinary function under abi.md. Two
instantiations never share code or a symbol, so `Option[Tryte]`,
`Option[[Word; 5]]` and `Option[Pair[Word, bool]]` are three layouts
side by side. A bound that an instantiation fails is reported at the
call that made it, naming the type and the bound, never later.

**Limits.** Each of these is reported at the call that makes the
instance, and each is a limit of this compiler, not of the language:

- a chain of instantiations deeper than 64: `instantiating f goes
  deeper than 64 levels`;
- a loop of calls whose type arguments grow each time round, which
  would never end (`fn f[T: Copy](x: T) { f((x, x)); }`), refused as
  soon as the loop closes: `instantiating f never ends: its type
  arguments grow each time round`;
- an instance whose type arguments come to more than 65,536 parts
  (each type a type is made of, itself included): `instantiating f
  makes types of more than 65536 parts`. This is the backstop for a
  growing loop the check above cannot see, so that no program makes the
  compiler build types past its memory;
- an instance with a value larger than memory, an error naming the
  type.

## 14. Traits

A trait names methods, with or without a default body, and associated
types:

```rust
enum Error { Missing, Full }

trait Store {
    type Key;
    fn load(inout self, b: Word) -> Result[Word, Error];
    fn key_of(self, b: Word) -> Self::Key;
    fn grow(inout self) -> Result[(), Error] { Err(Error::Full) }
}

struct MemStore { blocks: [Word; 9], used: Word }

impl Store for MemStore {
    type Key = Word;
    fn load(inout self, b: Word) -> Result[Word, Error] {
        if b < 0 || b >= self.used { return Err(Error::Missing); }
        Ok(self.blocks[b])
    }
    fn key_of(self, b: Word) -> Word { b * 2 }
}

fn first_key[S: Store](s: S) -> S::Key { s.key_of(0) }

fn read_pair[S: Store](inout s: S) -> Result[Word, Error] {
    let a = s.load(0)?;
    let b = Store::load(inout s, 1)?;
    Ok(a + b)
}
```

A method's first parameter is `self`, `inout self` or `sink self`, with
the modes of section 7, and a function without one is an associated
function. `Self` names the type the trait is for, inside the trait and
inside an `impl`. A trait method with no body must be given one by every
`impl`; one with a body is the default, used by an `impl` that does not
write its own. `type Key;` declares an associated type, `type Key =
Word;` in the `impl` gives it, and `S::Key` names it for a parameter `S`
bounded by the trait (`Self::Key` inside the trait). An `impl` that
leaves out a method with no default, gives an extra one, or changes a
signature, is an error naming the trait and the method. A method's
signature is compared with the trait's after the `impl`'s associated
types are substituted in it.

**Calls resolve statically.** `x.m()` finds `m` among the methods of
`x`'s type and, for a type parameter, among the traits its bounds name;
`Trait::m(x)` names the trait. Both end in one known function for each
instantiation, so a trait costs nothing at run time and there is no
`dyn` (section 12). A method name found in two traits for one type is an
error that asks for `Trait::m(x)`. An associated function of a
parameter is called `T::empty()`.

**Coherence.** `impl Trait for Type` and a generic `impl[T] Trait for
Type[T]` must stand in the module that declares the trait or the module
that declares the type, so two crates cannot give one type two
meanings. A second `impl` of one trait for one type is an error naming
both. A bound on the `impl`, `impl[T: Ord] Trait for Pair[T]`, applies
when the `impl` is used.

**Compiler-known traits.** `Eq`, `Ord`, `Copy` and `Clone` are empty
traits in the prelude (section 17), whose meaning is the compiler's.
They may be named in bounds, but are only derived (section 15), never
written with `impl`: a hand-written one would be an operator trait
(section 12), which stage 2 does not have, and `impl[T: Eq] Eq for
Pair[T]` is refused with an error that points to `#[derive]`. `Sync` is
marked, not implemented, and a bound may not name it yet (section 23).

## 15. Derive

```rust
#[derive(Copy, Clone, Eq, Ord)]
struct Point { x: Word, y: Word }

#[derive(Eq, Ord)]
enum Level { Low, Mid(Word), High { tag: Tryte } }

#[derive(Copy, Clone, Eq, Ord)]
struct Pair[A, B] { first: A, second: B }

fn main() -> Word {
    let a = Point { x: 1, y: 2 };
    let b = a;                           // a is Copy: still usable
    if a == b && Level::Low < Level::Mid(0) && (a <=> b) == Trit::Zero {
        a.x
    } else {
        0
    }
}
```

`#[derive(...)]` goes before a struct or enum, naming any of:

- **`Copy`:** the type is `Copy` (section 8), so using it copies it. It
  needs every field `Copy` (a field that is not is an error naming it)
  and `Clone` derived too, since a copy is also a clone:
  `#[derive(Copy)]` alone is an error that asks for
  `#[derive(Copy, Clone)]`.
- **`Clone`:** `x.clone()` gives a copy that is made field by field, so
  a type with a non-`Copy` field can be cloned too, when that field's
  type is `Clone`.
- **`Eq`:** `==` and `!=`, field by field in declaration order, and for
  an enum the variant first.
- **`Ord`:** `<`, `<=`, `>`, `>=` and `<=>` (a `Trit`), comparing fields
  in declaration order, and for an enum the variants in declaration
  order first, then the fields of one variant. `Ord` needs `Eq` derived
  too.

So a bound `T: Ord` implies `T: Eq`, and `T: Copy` implies `T: Clone`.

For a generic type the derive is conditional: `Pair[A, B]` is `Eq` when
`A` and `B` are, and a bound that asks for `Eq` on a `Pair[S, Word]`
where `S` does not derive `Eq` is an error at that use, naming `S` and
`Eq`. A field of a type that lacks the trait refuses the derive, naming
the field.

The primitives are `Clone`, and `Copy` as section 8 says. `Eq` is on
`bool`, `Trit`, `Tryte`, `Word`, `DWord`, a raw pointer and `()`, and
`Ord` on `Trit`, `Tryte`, `Word`, `DWord`. `Float` is neither `Eq` nor
`Ord`: its `==` has a NaN, so a `Float` field refuses those two derives,
and floats are compared as section 4 says. An array is `Copy`, `Clone`,
`Eq` and `Ord` as its element is; a tuple likewise (section 16); a
slice is none of them.

## 16. Tuples

```rust
fn divmod(a: Word, b: Word) -> (Word, Word) {
    (a / b, a % b)
}

fn main() -> Word {
    let (q, r) = divmod(17, 5);
    let t = (q, r > 1);
    match t {
        (3, true) => t.0 + 1,
        (_, _) => 0,
    }
}
```

`(a, b)` builds a tuple, `(Word, bool)` is its type, `t.0` and `t.1`
read an element, and a tuple pattern takes one apart in `let` and
`match`, with `..` for the rest of the elements: `(first, ..)`. A tuple
has two or more elements: `()` is the empty one (section 3), `(a)` is
`a` in parentheses, and a one-element tuple `(a,)` is refused. It is
laid out as a struct whose fields are the same types in the same order
(abi.md 1.2), so it needs no layout of its own.

`let` takes a name, `_` or a tuple pattern, and the pattern must match
every value, since a `let` has nowhere else to go: `let (q, true) = t;`
is an error naming the case it misses (`(_, false) is not covered`).
A pattern that may fail belongs in a `match` or an `if let` (section
18).

A tuple is `Copy`, `Clone`, `Eq` and `Ord` when all its elements are,
comparing element by element, so `(a, b) < (c, d)` works on two tuples
of `Word`s. It is not a place that can be matched through a borrow and
changed unless its own place is mutable, as a struct is. An element
cannot be a borrow: `let t = (a[0..2], 1);` is an error saying a borrow
cannot be a tuple element.

## 17. The prelude

A library written in Tryst ships with the compiler (`prelude.tst` in
`rust/tryst/src/`) and is in scope in every module without a `use`. A
program's own item of the same name hides the prelude's in its module,
so a stage 1 program that declares its own `Option` goes on working.

```rust
fn find(a: [Word], x: Word) -> Option[Word] {
    for i in 0..a.len() {
        if a[i] == x { return Some(i); }
    }
    None
}

fn main() -> Word {
    let r: Result[Word, Word] = Ok(4);
    find([1, 2, 3][..], 2).unwrap_or(-1) + r.unwrap()
}
```

What it holds:

- **`Option[T]`**, `None` or `Some(T)`, and **`Result[T, E]`**,
  `Ok(T)` or `Err(E)`. Each derives `Copy`, `Clone`, `Eq` and `Ord`
  (section 15), holding when every type argument has it. The variants
  are in scope by their own names, as well as `Option::Some` and the
  rest.
- **Methods on `Option[T]`:** `is_some(self)`, `is_none(self)`,
  `unwrap(sink self) -> T`, `expect(sink self, msg: [Tryte]) -> T`,
  `unwrap_or(sink self, sink default: T) -> T` and `ok_or[E](sink self,
  sink err: E) -> Result[T, E]`.
- **Methods on `Result[T, E]`:** `is_ok(self)`, `is_err(self)`,
  `unwrap(sink self) -> T`, `expect(sink self, msg: [Tryte]) -> T` and
  `unwrap_or(sink self, sink default: T) -> T`.

  A default or an error moves into the result, so it is `sink`, as the
  receiver is (section 7).
- **`Order`**, `Relaxed`, `Acquire`, `Release`, `AcqRel`, `SeqCst`, the
  memory ordering of an atomic operation (section 22); it derives
  `Copy`, `Clone` and `Eq`.
- **`UnsafeCell[T]`** and **`AtomicWord`** (section 22). Their `new`s
  are `const fn`s, so a `static` can be made with them.
- **The compiler-known traits** `Copy`, `Clone`, `Eq`, `Ord` and
  `Sync`, empty, so that a program can name them: the first four in
  bounds (section 14), `Sync` in its marker (section 23).

A program's functions are code whether it calls them or not; the
prelude's are code only where the program calls them, so a program pays
for none it does not use.

`unwrap` on a `None` panics with `unwrap on None`, and on an `Err` with
`unwrap on Err`; `expect` panics with the message it is given. There is
no `map`, `and_then` or `map_err`: they take closures, which are stage 3
(section 12). `match` and `?` do their work.

## 18. `?`, `if let` and `while let`

```rust
// MemStore and Error are section 14's.
fn sum_two(inout s: MemStore) -> Result[Word, Error] {
    let a = s.load(0)?;
    let b = s.load(1)?;
    Ok(a + b)
}

fn first_even(a: [Word]) -> Option[Word] {
    let mut i = 0;
    while i < a.len() {
        if a[i] % 2 == 0 { return Some(a[i]); }
        i += 1;
    }
    None
}

fn twice_first_even(a: [Word]) -> Option[Word] {
    let v = first_even(a)?;
    Some(v * 2)
}

fn describe(a: [Word]) -> Word {
    if let Some(v) = first_even(a) {
        v
    } else {
        -1
    }
}

struct Queue { items: [Word; 8], len: Word }

impl Queue {
    fn pop(inout self) -> Option[Word] {
        if self.len == 0 { return None; }
        self.len -= 1;
        Some(self.items[self.len])
    }
}

fn drain(inout q: Queue) -> Word {
    let mut total = 0;
    while let Some(x) = q.pop() {
        total += x;
    }
    total
}
```

**`e?`.** On a `Result[T, E]` in a function that returns `Result[_, E]`,
`e?` is the `Ok` value, and an `Err(e)` returns `Err(e)` from the
function at once. The error type is the same: there is no conversion
(section 12). On an `Option[T]` in a function that returns `Option[_]`,
a `None` returns `None`. `?` in a function whose result is neither, or
a `Result` of another error type, or mixing the two, is an error naming
both types. In a test function (section 11), which has no result, it is
an error.

**`if let P = e { .. } else { .. }`** runs the first block when the
pattern matches, with its bindings, and the `else` block, which may be
`else if` or `else if let`, when it does not. It is a `match` with one
pattern and a wildcard, and the same rules (section 5): the pattern's
bindings are projections when `e` is a borrowed place, and its value is
the block's value, so the two branches have one type, or the `else` is
left out and the value is `()`. **`while let P = e { .. }`** runs its
block while the pattern matches. A struct literal in `e` needs
parentheses, as in `if`. The pattern may be refutable; an irrefutable
one is a warning.

## 19. Functions that return a projection

```rust
struct Run { len: Word, data: [Word; 8] }

impl Run {
    fn words(self) -> [Word] from self {
        self.data[0..self.len]
    }
    fn words_mut(inout self) -> [Word] from self {
        self.data[0..self.len]
    }
}

fn total(r: Run) -> Word {
    let w = r.words();
    let mut t = 0;
    for i in 0..w.len() { t += w[i]; }
    t
}

fn clear(inout r: Run) {
    let w = r.words_mut();
    for i in 0..w.len() { w[i] = 0; }
}
```

`-> [T] from p` says the result is a view of parameter `p`. The result
type is a slice, the one borrow type, and `p` is `self` or a parameter
whose mode is `let` or `inout`; naming a `sink` parameter, one not in
the list, or a result that is not a slice is an error. The result is a
block-local borrow of the argument for `p` (section 7): read only when
`p` is `let`, exclusive and writable when it is `inout`. The call's
caller sees the argument as borrowed, as for any projection, for as long
as the result lives, to its last use in the block, so `clear` above may
not touch `r` between `words_mut()` and the last use of `w`. The body
must return a slice of `p`, `p` itself if `p` is a slice, or one of its
arrays or slices, or a call of another function that returns a
projection of `p`.

The result cannot be returned out of a block, put in a struct, enum,
tuple or array, or used as a type argument, as any projection: `let t =
(r.words(), 1);` is an error saying a borrow cannot be a tuple element,
and `Some(r.words())` one saying it cannot be a type argument. Passing
it straight to a call is fine, borrowed for the call:
`total_of(r.words())`.

## 20. Methods on primitives

```rust
fn main() -> Word {
    let a: Word = 3812798742493;      // the largest Word
    match a.checked_add(1) {
        Some(_) => 1,
        None => a.wrapping_add(1).abs().min(99).max(-4),
    }
}
```

Methods on `Tryte`, `Word` and `DWord` are called as `x.m(y)`, with the
receiver by value, as `Copy`:

| Method | Gives |
|--------|-------|
| `checked_add`, `checked_sub`, `checked_mul` | `Option[Self]`: `None` where the result is out of range |
| `checked_div`, `checked_rem` | `Option[Self]`: `None` where the divisor is zero |
| `checked_neg` | `Option[Self]`: always `Some`, since a balanced range is symmetric |
| `wrapping_add`, `wrapping_sub`, `wrapping_mul`, `wrapping_div`, `wrapping_rem`, `wrapping_neg` | `Self`: wrapped into range as `+ - * / %` and unary `-` do outside a test build (a zero divisor still traps) |
| `abs`, `min`, `max` | `Self`: the absolute value, the lesser, the greater |
| `signum` | `Trit`: the sign |
| `to_tryte` | on `Word` only, `Option[Tryte]`: `None` where the value does not fit a `Tryte` |

They are the same operations as `builtin::abs`, `min` and `max`
(section 9) and as the operators, written so that a program can ask
whether an operation overflowed and choose, where an operator would wrap
or, in a test build, trap. `as` still narrows by wrapping (section 3);
`to_tryte` is the narrowing that tells the caller when it would have
lost something. A literal in the argument takes the receiver's type.

## 21. Overflow in test builds

Under `--test`, `+`, `-`, `*` and unary `-` (and the compound
assignments `+=`, `-=` and `*=`) on a `Tryte`, `Word` or `DWord` panic
with `arithmetic overflow` when the exact result is out of range,
instead of wrapping:

```rust
fn bump(x: Word) -> Word { x + 1 }

#[test]
fn bump_at_the_top() {
    assert_eq(bump(1), 2);
    bump(3812798742493);          // panics: arithmetic overflow
}
```

A plain build wraps as section 4 says, so the program that ships is
unchanged and a test that exceeds a range is found before it does.
Unary `-` is on the list for completeness: a balanced range has no value
whose negation is out of range, so it never traps. `<<`, `/` and `%`
keep their meaning in every build, and so do `as`, the `wrapping_*`
methods (section 20), the builtins, and `fetch_add` on an `AtomicWord`
(section 22), which wraps in every build, as the machine's `amoadd`
does. A panic is as in section 9.

## 22. Addresses and atomics

```rust
static COUNTER: AtomicWord = AtomicWord::new(0);

fn next() -> Word {
    COUNTER.fetch_add(1, Order::Relaxed)
}

fn claim(flag: AtomicWord) -> bool {
    flag.compare_exchange(0, 1, Order::Acquire).is_ok()
}
```

**The address of a place.** `builtin::addr(place)` gives a `*const T`
and `builtin::addr_mut(place)` a `*mut T`, the address of a local, a
field, an element or a `static`. Both need `unsafe`, and `addr_mut`
needs a place that is `mut` (section 5). The pointer is a raw pointer
(section 3): it is not tracked, and using it is the program's own
responsibility.

**Atomic builtins** act on a word in memory, `p: *mut Word`, with
the address word aligned, and each is one instruction (the ordered load
and store, with their fences, a few). All need `unsafe`, and the last
argument `o` is an `Order` (section 17) that must be a constant, else it
is an error naming the argument. Any function may take an `Order`
parameter on the same terms: it is a compile-time parameter, each call
passes a constant `Order` (a variant, or an `Order` parameter of the
caller's own), and the function is instantiated once per value, as a
generic is per type. Since each instance is made at one value, an
`Order` parameter is never `inout` or `sink mut`: such a parameter is an
error where it is declared. A call sees a trait method's signature as
the trait writes it, so an `impl` method's parameter that is an `Order`
must be written `Order` in the trait too: one the trait writes as an
associated type that the `impl` sets to `Order` (`o: Self::O` with
`type O = Order`) is an error at the `impl`. The trait writing `Order`
and the `impl` writing `Self::O` is fine, as section 14 compares the
two. A receiver is never a constant `Order` parameter: `self` of type
`Order` is an ordinary value, so it cannot be an atomic's ordering. An
`extern fn` may take an `Order` on the same terms, each call passing a
constant; having no body to instantiate, it receives the value at run
time, as any enum argument (section 6): the address of a copy of its
one-tryte tag, from 0 for `Relaxed` to 4 for `SeqCst` (abi.md 1.3).
`AtomicWord`'s methods are such functions, passing `o` on to the
builtins:

| Builtin | Gives |
|---------|-------|
| `lr(p, o) -> Word` | the word, and a reservation (isa.md 7.9) |
| `sc(p, w, o) -> Trit` | stores `w` if the reservation holds: `Trit::Zero` on success, `Trit::Pos` on failure |
| `cas(p, expect, new, o) -> Word` | the old word; stores `new` if it equalled `expect` |
| `amoswap(p, w, o)`, `amoadd(p, w, o)`, `amomin(p, w, o)`, `amomax(p, w, o) -> Word` | the old word; stores `w`, the sum, the lesser, the greater |
| `amotlut(p, w, table, o) -> Word` | the old word; stores `tlut(old, w, table)`, the table applied trit by trit with the old word as `tlut`'s `a` and `w` as its `b`; `table` a constant, as `tlut`'s |
| `load(p, o) -> Word` | the word, read with a plain `lw` and the fences below |
| `store(p, w, o)` | stores `w` with a plain `sw` and the fences below |

The ordering becomes the instruction's bits: `Relaxed` none, `Acquire`
`.aq`, `Release` `.rl`, `AcqRel` and `SeqCst` `.aqrl`. The ordered load
and store, which `AtomicWord::load` and `store` make, take fences
instead (detrytus#116's mapping):

| Operation | `Relaxed` | `Acquire` | `Release` | `SeqCst` |
|-----------|-----------|-----------|-----------|----------|
| `load` | `lw` | `lw; fence r, rw` | an error | `fence rw, rw; lw; fence r, rw` |
| `store` | `sw` | an error | `fence rw, w; sw` | `fence rw, w; sw; fence rw, rw` |

A load releases nothing and a store acquires nothing, so `load` refuses
`Release` and `AcqRel`, and `store` refuses `Acquire` and `AcqRel`, as
errors naming the ordering; through an `Order` parameter, at the call
that makes the instance. Atomic operations are on `Word`s: an `amoadd`
on a `*mut Tryte` is an error. They reach RAM only; a device or boot
page address faults, as isa.md 7.9 says.

**`UnsafeCell[T]`.** The cell whose contents may change under a shared
borrow, so the compiler never assumes a `let` borrow of one stays fixed.
`UnsafeCell::new(sink v: T)`, a `const fn`, makes one and `get(self) ->
*mut T` gives the address of its contents; using that pointer needs
`unsafe`. It is the only way for a value to change through a shared
borrow. A `let` borrow of a struct is its place (section 7), so `get`
on a borrowed cell, or on a cell inside a borrowed struct, gives the
address of the cell itself, never of a copy; and a cell is not `Copy`
or `Clone`, so neither is a type that holds one.

**`AtomicWord`** wraps an `UnsafeCell[Word]` and is lock free for every
operation and ordering. Its methods take `self` shared, since the cell
does the changing, and need no `unsafe`:

| Method | Does |
|--------|------|
| `AtomicWord::new(w: Word)` | makes one; a `const fn` |
| `load(self, o: Order) -> Word`, `store(self, w: Word, o: Order)` | an ordered read and write |
| `swap(self, w: Word, o: Order) -> Word` | `amoswap` |
| `fetch_add(self, w: Word, o: Order) -> Word` | `amoadd`, wrapping in every build (section 21) |
| `fetch_min(self, w: Word, o: Order) -> Word`, `fetch_max` | `amomin`, `amomax` |
| `compare_exchange(self, current: Word, new: Word, o: Order) -> Result[Word, Word]` | `cas`: `Ok` with the old word when it was `current` and `new` is stored, `Err` with the word found otherwise |

**`const fn`.** `const fn name(params) -> T { .. }` is a function whose
body is one struct or enum literal whose fields are constants,
parameters, calls of other `const fn`s, or arrays and literals of
these. Called with constants in a `static`'s initialiser (section 6),
it is evaluated at compile time; that is what lets `AtomicWord::new(0)`
initialise a `static`. A `const` cannot call one, since a `const fn`
gives a struct or enum and a `const` holds neither. It may also be
called at run time with any arguments, as an ordinary function. It
takes no `self`. A body with anything else in it, or a call in a
`static` initialiser with an argument that is not constant, is an
error.

## 23. Thread safety

A type is `Sync` unless it holds an `UnsafeCell` or a raw pointer,
directly, through its fields or through its type arguments, and has no
`unsafe impl Sync for T {}`. The search for one stops at a field whose
type has such an `unsafe impl`, so a struct holding an `AtomicWord` is
`Sync`:

```rust
struct Config { limit: Word }                 // Sync: plain data
struct Counter { hits: AtomicWord }           // Sync: AtomicWord is marked
struct Slot { cell: UnsafeCell[Word] }        // not Sync
struct Shared { p: *mut Word }                // not Sync

unsafe impl Sync for Shared {}                // the marker: now Sync

static LIMIT: Config = Config { limit: 9 };   // fine
static HITS: Counter = Counter { hits: AtomicWord::new(0) };   // fine
// static BAD: Slot = Slot { cell: UnsafeCell::new(0) };       // refused
```

A non-`mut` `static` whose type is not `Sync` is refused with `a static
shared between threads must be Sync`, naming the static, its type and
the part that is not `Sync` (`which holds UnsafeCell[Word]`).
`static mut` is unchanged: it is reached only in `unsafe`, and the
program answers for it (section 9). `AtomicWord` is marked `Sync` in the
prelude, so a type built from it is `Sync` too. `unsafe impl Sync for
T {}` is the program saying it has checked, as `// SAFETY:` comments do
(section 9): it has no body, may be written only in the module that
declares `T` (section 14), and says nothing else. Since stage 2 has no
stored references and no closures, statics are the only way threads
share data, and this rule keeps data races out of safe code. The rule
is applied to statics only: a bound cannot name `Sync` yet, and `T:
Sync` is refused (section 12). `Send`, moving a value into another
thread, comes with `spawn` (section 12).
