# Tryst

Version 0.8, **draft**. Sections 1 to 11 are stage 1 of the language,
sections 13 to 23 are stage 2: generics, traits, tuples, `Option`,
`Result` and `?`, projections that are returned, methods on primitives,
overflow traps in test builds, atomics and a thread-safety rule, and
sections 24 to 28 are the first part of stage 3: closures and the `Fn`
traits, iteration, borrow-holding types, crates and the server section.
Sections 29 to 31 are its second part: destructors, the heap with
`Vec`, `String` and `Box`, and formatted text. 0.5 changes 0.4 where it
must: `for` takes slices and iterators, a struct may hold a slice
(section 26), `use` reaches named crates (section 27), `extern static`
is new (section 28), and a method may have a register's name (section
2). 0.6 changes 0.5 where a place is used in one expression with
something that changes it (section 7), and where a temporary ends
(sections 7 and 29). 0.7 adds `builtin::csrr` and a promise about raw
pointers (section 9), and passes a `Copy` struct of one word by value
(section 7). 0.8 adds match guards (section 5) and `let .. else`
(section 18), and `let` takes any pattern (section 16). The compiler
builds and checks all of them.
Section 12 says what is still missing. Later stages add to the language
and may change it as the compiler meets real programs.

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
  A method's name may be one, as its symbol is under its type's
  (`Sum`'s `zero`, section 25).
  `Self` names the type an `impl` or a trait is for (sections 13 and
  14), so it cannot be part of the type its `impl` is for.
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

A slice type `[T]` appears in only five places: as the type of a
`let` or `inout` parameter, as a local bound by `let` to a slice
expression, a string literal or a call of a function that returns a
projection (sections 7 and 19), as the type of a string literal itself
(section 10), as the result of a function that says which parameter it
borrows from (`from`, section 19), and as a field of a struct or a
variant's payload, which makes that type borrow-holding (section 26)
and the field read-only (see the struct paragraph below). It is never a
tuple element, a type argument, any other function's result, a
`static`, a `sink` parameter or an array's element, and a slice cannot
be copied out of the block that made it.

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

A field may be a slice, which makes the struct borrow-holding (section
26). A slice held in a field is read-only, whatever holds it: `w.rows[0]
= 5` and `clear(inout w.rows)` are refused, since the field's type does
not say whether the view it came from may be written. The struct's other
fields are its own and change as any field does.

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
| `a..b` `a..` `..b` `..` | a range of `Word`s, only in a slice index, a `for` (section 5) and as a method's receiver (section 25) |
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
  `for d in v` and `for inout d in v` walk a slice, and `for x in it`
  an iterator (section 25).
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

An arm is `pattern => expression`, or `pattern if guard => expression`
(below), and arms are separated by commas; the comma after an arm whose
expression is a block may be left out.

Patterns are: a literal (integer, `true`, `false`, a `Trit` value, a
character), a range `a..=b` of constant integers, `_`, a name (which
binds), a variant or struct with patterns for its parts (`..` leaves
out the rest of the fields), and alternatives joined by `|`, which must
bind the same names. Patterns nest. A name in a pattern is never `mut`:
bind it, then write `let mut y = x;`.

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
  projection, and a binding to a `Copy` part is a copy. An array or a
  struct is not copied until it has to be, so the place it is a part of
  does not change while such a binding is used; a one-word struct
  (section 7) is copied at once, as a `Word` is.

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
A `match` on a `Word` or a `Tryte` with many arms on numbers close
together compiles to one jump through a table, so its last arm is
reached as fast as its first; any other tries its arms one by one, and
so does one with a guard, whatever it matches.

**A guard**, `P if c => e`, is a `bool` tried when `P` matches. If it is
false, the next arm is tried:

```rust
fn take(sink o: Option[String], most: Word) -> String {
    match o {
        Some(s) if s.len() <= most => s,       // s moves out here
        Some(s) => String::of(s[..most]),      // still whole
        None => String::new(),
    }
}
```

- The names of `P` can only be looked at in `c`: each is a read-only
  view of its part, whatever is matched, or a copy of a `Copy` part.
  Changing one, moving one, or passing one `inout` or `sink` is an error
  that says to do it in the arm.
- What is matched is borrowed while `c` runs, whether `P` binds a name
  or not, so `c` can neither change nor move it. Where it is an `inout`
  place, a `match`, `if let` or `let` pattern inside `c` that names it
  or a part of it is an error too: such names could change it. Copy it
  first, `let q = p.0;`, or call a method on it. `c` may change other
  things, and what it changed stays changed when it is false. A local it
  may have moved is moved in the arms after, and one only it assigns is
  not assigned there.
- A part moves into its binding after `c` holds. When `c` is false
  nothing has moved, and the next arm finds the value whole.
- Where `P` is `A | B` and both match, `c` is tried once, with the names
  as the first of them binds them. Rust tries it with each.
- An arm with a guard covers nothing, whatever its guard says: `x if
  true` is not looked into. An arm that earlier ones cover is a warning,
  with a guard or without.
- `if let` is no guard: match inside the arm.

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
- `extern static NAME: T;` declares data written in assembly, reached
  only in `unsafe` (section 28).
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
`Enum::Variant`. Each file is loaded once. A path that starts at the
name of a crate given to the compiler reaches that crate (section 27).

`fn main()`, in the root module, takes no parameters and returns a
`Word`, the program's exit status, or nothing, which exits with 0.

**Symbols.** Functions are emitted under their module path joined by
`.` (`num.add`), so listings and the debugger name them, and methods
and associated functions under their type's path (`num.Big.add`); an
item of the root module has its name alone (`main`, `Point.norm`). An
`extern fn` is the assembly symbol it names, and the start code
provides `_start`, `putc` and `tryst_panic` (section 9), and
`tryst_brk` and `tryst_write` where a program needs them (sections 30
and 31). Those names are taken: a root item with one of them is an
error, unless it is an `extern fn` declaring the start code's own. Two
items that would have the same symbol, such as two root items of one
name, are an error naming both. A crate's symbols begin with its name
and `$` (section 27). An `extern static`'s symbol is its name, as an
`extern fn`'s is.

## 7. Parameters and borrows

A parameter says how the callee holds its argument:

| Mode | Written | The callee | The call writes |
|------|---------|------------|-----------------|
| `let` | `name: T` | reads it; a shared borrow | `f(x)` |
| `inout` | `inout name: T` | reads and changes it; an exclusive borrow | `f(inout x)` |
| `sink` | `sink name: T` | owns it; the argument moves in | `f(x)` |

A `let` argument of a `Copy` primitive, a raw pointer or a one-word
struct (below) is simply passed by value. A `let` or `inout` argument of
any other type, a `Copy` array included, is a borrow of the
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
that. The temporary lives to the end of its statement (section 29 says
exactly where), so a view of one passed straight to a call lasts as
long as that call: `two(mk(1).words(), mk(50).words())` reads both
(section 19). Bound by `let`, `let w = mk(1).words();`, the view would
outlive its temporary, and is an error that asks for the value in a
local first.

**A one-word struct is passed as its word.** That is a struct that is
`Copy` (section 8) and has exactly one field, whose type is `Word`, a
raw pointer or another one-word struct, once its type arguments are
filled in. A tuple, an array, an enum or a closure is never one, nor is
a struct of one `Tryte`. It is copied where it is read, as a `Word` is,
so `struct Page { at: Word }` costs no more than the bare number:

```rust
#[derive(Copy, Clone)]
struct Page { at: Word }

fn next(inout p: Page) -> Word { p.at += 1; p.at }
fn two(p: Page, n: Word) -> Word { p.at * 100 + n }

two(p, next(inout p))     // `two` gets `p` as it was before `next`
```

For a larger struct that call is an error, since `p` is borrowed while
`next` changes it. So a second field, a private one too, can make such a
caller stop compiling. Code generic over `T` is held to the stricter
rule. In memory, as a field, an element or a static, a one-word struct
is laid out as any struct is.

**References cannot be stored.** There are no reference types. A
borrow exists only as a parameter for the length of a call, or as a
projection held in a local; a struct, closure or iterator that holds
one is borrow-holding, and is held in a local alike (section 26).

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
its block. (A struct that is itself borrow-holding, section 26, may hold
one, and is held in a local alike.) The error says `a borrow cannot
outlive its block`. Passing `a[i..j]` straight to a call borrows it for
that call, `let` or `inout`, as passing a field does. A field bound by
`let`, `let f = s.inner;`, is not a projection: it is copied or moved
(section 8). A function may return a projection of one of its
parameters, when it says so with `from` (section 19).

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

**A place stays borrowed until it is used.** The parts of an expression
are worked out left to right, and some of them are kept as an address or
a view while the later ones run: an argument, a receiver or an operand
of a comparison that is neither a primitive nor a one-word struct, a
slice expression, and the part of a path before an index. Such a place
is borrowed from there until the expression uses it, so a later part
cannot change it:

```rust
see(s, change(inout s));         // s, two words: borrowed for see
W { rows: a[..], n: change(inout a) };   // the view is kept
s.v[0][grow(inout s)];           // s.v[0] is kept while grow runs
```

are errors that name the place and the change. How the view is come by
makes no difference: a part of what a call returns (`rows(t)[0]`) and
the value of a block or an `if` (`{ let z = a[..]; z }`) keep what they
view borrowed as a slice expression would. A primitive is read at
once and is not kept, so `f(a[0], change(inout a))` on an array of
`Word`s passes the old element; and a `Copy` struct put in a literal is
copied at once. In an assignment the value is worked out before the
place, so `a[i] = change(inout a)` is fine.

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
- out of a function, by `return`;
- out of a block, a branch of an `if` or an arm of a `match`, as its last
  expression, whatever then uses the value: `len({ s })` moves `s`, and
  `len(s)` does not.

A value that is not moved away is dropped at the end of its scope
(section 29). After a move the binding is moved: reading it is an error
that names the binding and the line of the move, until it is assigned
again. The compiler tracks each local's state, initialised or moved,
along every path, so a value moved in one branch of an `if` or one arm
of a `match` cannot be used after it. A field of an owned local or
`sink` parameter can be moved out on its own, by `let f = s.field;` or
any of the moves above, leaving the other fields usable and `s` as a
whole unusable until it is assigned again. Matching an owned local or
`sink` parameter moves the parts its bindings name in the same way
(section 5), and `let .. else` does (section 18). An arm with a guard
moves them only once the guard holds, so after a false one the value is
whole.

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
pass it to a `let` parameter. To take one out of a `Vec`, `remove` it,
`pop` it, or `replace` it with another (section 30).

Nothing can be moved out of a value whose type implements `Drop`: its
`drop` needs all of it (section 29).

## 9. `unsafe`, builtins and panics

`unsafe { ... }` marks code whose safety the compiler cannot check, and
is needed for:

- dereferencing a raw pointer, `*p`, to read or (through `*mut T`)
  write;
- reading or writing a `static mut` or an `extern static`;
- builtins that reach memory, CSRs or the system (`builtin::csrr` and
  `sys`);
- calling an `extern fn`;
- taking the address of a place, `builtin::addr` and `addr_mut`, and the
  atomic builtins (section 22);
- the builtins that move values through raw pointers, `take`, `put`,
  `copy`, `size` and `slice` (section 30).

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
| `csrr(N)` | the CSR numbered `N`, a constant (8.2); `unsafe` |
| `sys(a0, ...)` | up to six arguments in `a0` onward, `sys`, the result from `a0`; `unsafe` |

A number that names no CSR is an error. Every `csrr` in a program is one
instruction, made in program order with the others and with the accesses
to memory around it, whether its result is used or not: two reads of
`cycle` are two reads.

**Accesses through raw pointers are all made**, for the same reason: a
device's register may be behind one. A read or write of `*p`, where it
is a one-word struct or a primitive of a word or less, is exactly one
load or store, used or not, in program order with the others and with
`csrr`. The compiler never merges, drops, repeats or moves one. A
`DWord`, or a larger struct or an array, takes several, in an order that
is not promised.

A pattern on `*p` (`match`, `if let`, each round of `while let`) reads
such a struct or primitive once to test it. Of an enum or a larger
struct it reads the parts its patterns name, as often as they are
tested. A name bound through a `*mut` is the place itself (section 5),
so each read or write of the name is one more access. To work on what
was tested, read it first: `let v = *p;`.

This is about the instructions a hart runs: the order in which another
hart or a device sees them is the memory model's (isa.md 5.5), and takes
a fence or an atomic.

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

The checksum builtin works on a buffer:

| Builtin | Gives |
|---------|-------|
| `bsum(sum: Word, octets: [Tryte]) -> Word` | `bsum`: the Internet checksum's sum of the octets, going on from `sum` modulo 2³² (7.14) |

The octets are taken as network-order pairs, the high one first, a last
odd octet as the high one of its pair, and each tryte counts modulo 256.
With any octets the result is from 0 to 65,535, and the checksum a
header carries is `65535 - result`; an empty slice gives `sum`
unchanged, folded to 16 bits or not. A buffer may be summed in pieces,
each going on from the last one's result, when every piece but the last
has an even length. A slice carries its length, so `bsum` reads nothing
past it and needs no `unsafe`.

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
stops the machine with exit status 1. Nothing is unwound, and nothing
is dropped (section 29).

**Debug asserts.** `debug_assert(c)` and `debug_assert_eq(a, b)` take
the operands `assert` and `assert_eq` take and panic with the same
messages, `assert failed` and `assert_eq failed`, but only in a build
that runs them: one with `--checks`, and every test image (section 11).
Any other build leaves them out: nothing of them is in its output, no
code, no data, and they cost no steps. They are for checks too costly to
make on every call of a program that ships, such as a data structure's
invariants.

They are checked in every build all the same: names, types, moves and
borrows, as any other expression is, so a program with an error in one
is refused whether its build runs it or not, and a check cannot rot
unseen in the builds that skip it. The checks take the operands as code
that may not run, as the body of an `if` whose condition they cannot
know: what an operand assigns is not assigned after the assert, so a
later read of it is refused; what it moves may be moved; and a panic or
`return` in it does not end the path. Only the evaluation is left out, so
whatever the condition or an operand does, such as calling a function
that writes a static, happens only in a build that runs it. A program
must not rely on such effects: a correct one computes the same with
checks or without.

```rust
fn take(inout free: Word, n: Word) {
    free -= n;
    debug_assert(free >= 0);
}
```

`--checks` goes with `-S`, `--section` (section 28) and `--crate`; a
test image runs them without it. It turns on nothing else: arithmetic
still wraps, as in every build but a test image (section 21).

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
its name still works in the debugger's expressions. Together they may
reach no further than an address can: if the program would begin past
the largest `Word`, the error is at the static that is too many. (A crate's or the
prelude's static that nothing uses has no symbol at all.)

A static of the prelude or of a crate (section 27) is part of the output
only where emitted code uses it, as its functions are code only where
called; a program's own statics are always emitted. A crate's test model,
a large disk of zeros, thus costs a program that does not touch it
neither reserved RAM nor data.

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
lower at a time, top down, then one at the frame's bottom. A frame of
more than 59,049 pages, the RAM `detrytus run` gives by default, is an
error at its function. The guard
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
position, like any slice; a slice of a slice is not checked to start
or end on a character, and one of a `String` is (section 30). Text
crossing to a byte-based world (UTF-8 on a network, in a file format)
is converted at that edge.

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

`detrytus run` runs the image. A test build also runs the debug asserts
(section 9) and traps arithmetic overflow (section 21).

## 12. What is still missing

A program that uses one of these is refused, never approximated. The
error has one form, `WHAT is not supported yet (WHEN)`, where `WHEN` is
the stage that brings it or, where the design names no stage, what it
waits on. `Send`, a `Sync` bound, an operator trait, a macro, a type
alias and a function pointer type are refused in that form; the rest, a
`for` over something that is not a range, slice or `Iterator`, a crate
that is not named, a call of something that is not a function, a
pointer to a slice and a tuple in a `static`, are refused in words of
their own, as each item says. A name is refused only when the program
leaves it unknown: a program's own `Send` or `Add` is its own, as with
the prelude's names (section 17).

- a closure's type, which cannot be written (section 24): a function
  cannot return a closure, and there is no `dyn` or function pointer
  type (below). A `for` over something that is neither a range, a
  slice nor an `Iterator` (section 25) is a plain error naming its type;
- `Send`, and with it moving a value into another thread, and a bound
  that names `Sync`, `T: Sync`, with no stage planned: the
  thread-safety rule is `Sync` for statics alone (section 23);
- operator traits, with no stage planned: `+` and the other operators
  stay on primitives, and a library type gets methods (`add`, `band`).
  `Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not`, `Shl`, `Shr`,
  `BitAnd`, `BitOr`, `Index`, `IndexMut` and the `Assign` forms of the
  binary ones are refused naming the trait. A hand-written `Eq`, `Ord`,
  `Copy` or `Clone` is refused for the same reason, with an error that
  points to `#[derive]` (section 15);
- text to `Float`: `parse_word` reads a whole number (section 30), and
  nothing yet reads a fraction with correct rounding;
- macros, a call `m!(..)` or `macro_rules!`: whether they come at all
  is a later decision, and the error says so;
- crates not named to the compiler: `use` reaches the program's own
  modules, the prelude (section 17) and the crates named on the
  command line (section 27), and nothing else. A `use` whose first name
  is neither a module of the root nor a named crate, `use std::mem;`,
  is refused with a plain error that says a crate is named with
  `--crate NAME=PATH`, and so is a path in code or a type that starts
  at `std`, `core` or `alloc`, and `extern crate foo;`. A path that
  starts at `prelude` is refused as well: the prelude's names are in
  scope without one;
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

What stage 2 listed as missing and stage 3's first part brings:
closures and the `Fn` traits (section 24); `for` over slices and
iterators, the slice, `Option` and `Result` methods that take closures
(section 25); borrow-holding types (section 26); crates named to the
compiler (section 27); and the server section with `extern static`
(section 28). Its second part brings `Drop` (section 29), the heap and
its types (section 30), and `Show`, `format` and the print forms
(section 31).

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
call that made it, naming the type and the bound, never later. A type
that is written out has its struct's or enum's bounds checked where it
is written, behind a pointer too. So where `Map[K: Ord]` is declared,
`Map[K]` needs `K: Ord` in scope: an `impl` for it is `impl[K: Ord]
Map[K]`.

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
- an instance with a value larger than a word can count,
  3,812,798,742,493 trytes, an error naming the type. (A type written
  out that is as large is refused where it is written.)

A struct or enum may hold itself behind a raw pointer, a `Box` or a
`Vec`, directly or through other types. One that does so at larger
arguments each time, `struct S[T] { p: Vec[S[(T, T)]] }`, is made of
types that never end, and is refused where it is declared, as holding
types that grow without end. One that holds itself in any other way has
no size, and is refused there too. (When only an associated type makes
it grow or hold itself, the error is at the instance.)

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
bounded by the trait (`Self::Key` inside the trait and the `impl`). One
may be given by another of the same `impl`, but not, in the end, by
itself. An `impl` that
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
when the `impl` is used. The type a trait's `impl` is for names each of
the `impl`'s type parameters, since nothing else gives them a value:
`impl[T] Trait for Word` is refused, and so is one that names `T` only
in `T::Key`.

A `where` clause may bound a whole type, `where S[T]: Ord`. Where it is
in scope, `S[T]` has what a parameter with that bound would.

**Compiler-known traits.** `Eq`, `Ord`, `Copy` and `Clone` are empty
traits in the prelude (section 17), whose meaning is the compiler's.
Those four may be named in bounds, but are only derived (section 15),
never written with `impl`: a hand-written one would be an operator
trait (section 12), which stage 2 does not have, and `impl[T: Eq] Eq
for Pair[T]` is refused with an error that points to `#[derive]`.
`Fn`, `FnMut` and `FnOnce` are known the same way, and are written
only in bounds, with arguments (section 24). `Sync` is marked, not
implemented, and a bound may not name it yet (section 23).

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
slice is none of them, and nor are `Vec`, `String` and `Box`: section 30
has `same` and `compare_text`. A type with `Drop` is neither `Copy` nor
`Clone` (section 29).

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

`let` takes a name, `_` or a pattern (section 5), a struct's as well as
a tuple's: `let Point { x, y } = p;`. The pattern must match every
value, since such a `let` has nowhere else to go: `let (q, true) = t;`
is an error naming the case it misses (`(_, false) is not covered`). A
pattern that may fail takes an `else` block (section 18), or belongs in
a `match` or an `if let`. A lone name is always a new local here, also
where a unit variant or a constant has that name.

A tuple is `Copy`, `Clone`, `Eq` and `Ord` when all its elements are,
comparing element by element, so `(a, b) < (c, d)` works on two tuples
of `Word`s. It is not a place that can be matched through a borrow and
changed unless its own place is mutable, as a struct is. An element
cannot be a borrow: `let t = (a[0..2], 1);` is an error saying a borrow
cannot be a tuple element.

## 17. The prelude

A library written in Tryst ships with the compiler (`prelude.tst` and
`library/` in `rust/tryst/src/`) and is in scope in every module without
a `use`. A program's own item of the same name hides the prelude's in
its module, so a stage 1 program that declares its own `Option` goes on
working. In a method call, a method of a program's own trait hides one
of the same name that a trait of the prelude gives the type.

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

  Both also have the methods that take closures (section 25).

  A default or an error moves into the result, so it is `sink`, as the
  receiver is (section 7).
- **`Iterator`**, and the iterators `Range`, `Copied[T]` and
  `Indices`, with the adapters on `Iterator` (section 25), whose
  iterators are `Map`, `Filter`, `Enumerate` and `Take`; `Sum`,
  which `sum` needs, implemented for `Word`; and the methods of `[T]`
  that take closures.
- **`Order`**, `Relaxed`, `Acquire`, `Release`, `AcqRel`, `SeqCst`, the
  memory ordering of an atomic operation (section 22); it derives
  `Copy`, `Clone` and `Eq`.
- **`UnsafeCell[T]`** and **`AtomicWord`** (section 22). Their `new`s
  are `const fn`s, so a `static` can be made with them.
- **`Drop`** and `drop(x)` (section 29).
- **`Vec[T]`, `String` and `Box[T]`**, and with them `replace`, `swap`,
  `compare_text`, `parse_word`, `starts_with`, `ends_with`, `find`,
  `trim` and more methods on slices and `Option` (section 30).
- **`OrdMap[K, V]`**, a map in the order of its keys, and **`Key`**, the
  trait that says the order (section 30).
- **`Show`, `Writer`**, and the forms `format`, `write`, `print`,
  `println`, `eprint` and `eprintln` (section 31).
- **The compiler-known traits** `Copy`, `Clone`, `Eq`, `Ord` and
  `Sync`, empty, so that a program can name them: the first four in
  bounds (section 14), `Sync` in its marker (section 23); and `Fn`,
  `FnMut` and `FnOnce`, which take arguments (section 24).

A program's functions are code whether it calls them or not; the
prelude's are code only where the program calls them, so a program pays
for none it does not use.

`unwrap` on a `None` panics with `unwrap on None`, and on an `Err` with
`unwrap on Err`; `expect` panics with the message it is given. `map`,
`and_then` and `map_err` take closures and are section 25's. `match`
and `?` do their work.

## 18. `?`, `if let`, `while let` and `let .. else`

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

**`let P = e else { .. };`** binds the names of `P` for the rest of the
block when the pattern matches, and runs the `else` block when it does
not:

```rust
fn sum_of_two(a: [Word]) -> Word {
    let Some(x) = first_even(a) else { return -1; };
    let Some(y) = first_even(a[1..]) else { return x; };
    x + y
}
```

- The `else` block must not reach its end: it leaves by `return`,
  `break` or `continue`, panics, or loops for ever. The names of `P` are
  not in scope in it, and a name they hide still is.
- The names get what a `let` pattern's do (section 16): the parts of an
  owned value move into them, and those of a borrowed place are
  projections, which live to the end of the block. One that would view a
  temporary is an error (section 29).
- When the pattern does not match, the temporaries of `e`, its value
  among them if it is one, are dropped before the `else` block runs.
- With an `else`, a lone name after `let` is read as in a `match`: the
  name of a unit variant or a constant is that value, `let None = e else
  { .. };`. Any other name, and `_`, takes every value, so there is
  nothing to fail, which is an error; a longer pattern that always
  matches is a warning.
- An `e` that ends in `}` needs parentheses before `else`, as in Rust:
  `let Some(x) = (match a { .. }) else { .. };`.
- `let mut x = e else { .. };` is refused, as `mut` in any pattern is.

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
`p` is `let`, exclusive and writable when it is `inout`. So a function
does not return from an `inout` parameter what may be a view of
something read-only: a slice held in a field (section 3), a static, or
a part of a `String`. What a call gives counts as one when the call only
reads a value that holds a slice, or one of a generic type, which may. A
function that has to change `p` and give such a view returns a struct
that holds it. The call's caller sees the argument as borrowed, as for any projection, for as long as the result lives, to its last use in the block, so `clear` above may
not touch `r` between `words_mut()` and the last use of `w`. The body
must return a slice of `p`, `p` itself if `p` is a slice, or one of its
arrays or slices, or a call of another function that returns a
projection of `p`.

The result cannot be returned out of a block, put in a tuple or array,
or used as a type argument, as any projection (a struct that holds it is
borrow-holding, section 26): `let t =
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
responsibility. A `let` parameter of a primitive, a raw pointer or a
one-word struct (section 7) is the callee's own copy, so its address is
good only until the callee returns.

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
the part that is not `Sync` (`which holds UnsafeCell[Word]`). `static
mut` is unchanged: it is reached only in `unsafe`, and the program
answers for it (section 9). `AtomicWord` is marked `Sync` in the
prelude, so a type built from it is `Sync` too. `unsafe impl Sync for T
{}` is the program saying it has checked, as `// SAFETY:` comments do
(section 9): it has no body, may be written only in the module that
declares `T` (section 14), and says nothing else. Since stage 2 has no
stored references, and no `spawn` to carry a closure into a thread,
statics are the only way threads share data, and this rule keeps data
races out of safe code. The rule is applied to statics only: a bound
cannot name `Sync` yet, and `T: Sync` is refused, as is `Send`, which
would mark what may move into another thread (section 12).

## 24. Closures and the `Fn` traits

A closure is `fn` followed by parameters and a body. The body is one
expression, or a block when it needs statements:

```rust
fn apply[F: Fn(Word) -> Word](f: F, x: Word) -> Word {
    f(x)
}

fn double(x: Word) -> Word { x * 2 }

fn main() -> Word {
    let k = 5;
    let a = apply(fn(x) x + k, 10);          // 15
    let b = apply(fn(x: Word) { x * x }, 4); // 16
    let c = apply(double, 4);                // 8: a function is one too
    a + b + c
}
```

`|` is not a closure's delimiter: it stays tritwise union
(section 4), and `fn` is the word that already means a function. A
parameter's type and its mode are optional and are read from the bound
the closure meets, here `F: Fn(Word) -> Word`; a mode that is written
(`fn(inout a) ..`) is checked against the bound. A closure with no
parameters is `fn() e`. A closure has a type of its own that cannot be
written, so it can be bound by `let` and passed on, but never named:
`fn(Word) -> Word` as a type is still a function pointer type, refused
as section 12 says.

**Taking a closure.** `Fn`, `FnMut` and `FnOnce` are compiler-known
traits, as `Copy` and `Eq` are (section 14). They are written in a
bound only, with the arguments in parentheses and the result after
`->`, and never implemented by hand:

```text
fn each_mut[F: FnMut(inout Word)](inout v: [Word], inout f: F)
fn once[F: FnOnce() -> Word](sink f: F) -> Word
fn wrapped[F](f: F, x: Word) -> Word where F: Fn(Word) -> Word
```

A closure that only reads what it captures is `Fn`. One that changes a
capture is `FnMut`, and one that moves a capture out is `FnOnce`. `Fn`
implies `FnMut`, which implies `FnOnce`, so a bound is met by every
closure at least as capable. Calling `f(x)` is allowed on a value whose
type has such a bound, and the parameter holding it takes the mode the
call needs: `let` for `Fn`, `inout` for `FnMut` (the call changes the
closure), `sink` for `FnOnce` (the call uses it up). A closure literal
or a function passed for an `inout` parameter is a temporary the callee
may change, and is written without `inout`. A field is called in
parentheses, `(self.f)(x)`, since `self.f(x)` is a method call. Calls
resolve statically, as section 14 says of every bound: each closure has
its own instance of the function it is passed to, nothing is boxed and
there is no `dyn`.

**A function as a closure.** A named function, or a method by its path
(`Dev::is_free`, `Self::is_free`), meets any bound its signature fits,
as in `apply(double, 4)` above; a `let` parameter of a `Copy` type
fits where the bound asks for `sink`, since the copy is what is passed.
A function is not a value otherwise:
calling something that is not a function or a closure stays an error
(section 12).

**What a closure captures** follows how it uses each name it takes from
the enclosing function: a read borrows it as `let`, a change borrows it
`inout`, and a move moves it, so the closure is `Fn`, `FnMut` or
`FnOnce` by its body. A read of a `Copy` value copies it instead, when
the closure is made: the closure holds no borrow of it, and a later
change of the place is not seen by the closure. A read of a part of a
value that is not `Copy` still borrows the whole value. The borrows are
those of section 7: a captured `inout` borrow is exclusive, so the place
it covers is out of reach until the closure's last use, as for a
projection.

```rust
fn each_mut[F: FnMut(inout Word)](inout v: [Word], inout f: F) {
    for inout x in v { f(inout x); }
}

fn once[F: FnOnce() -> Word](sink f: F) -> Word { f() }

fn wrapped[F](f: F, x: Word) -> Word where F: Fn(Word) -> Word {
    f(f(x))
}

struct Token { n: Word }
fn spend(sink t: Token) -> Word { t.n }

fn main() -> Word {
    let mut seen = 0;
    let mut v = [1, 2, 3];
    each_mut(inout v[..], fn(x) { seen += 1; x += seen; });
    let t = Token { n: 7 };
    let n = once(fn() spend(t));         // t moves into the closure
    seen + v[2] + n + wrapped(fn(x) x + 1, 5)
}
```

**A closure that captures a borrow is borrow-holding** (section 26),
like any other value that holds one. It may be passed to any
parameter, `let`, `inout` or `sink`, and may be stored in a field of a
type that is itself borrow-holding, which a generic struct holding it
is. It is refused where section 26 refuses a borrow-holding value: it
cannot be returned, by `?` either (except by a `from` projection or by
passing it through a `sink` parameter, as an adapter does), put in a
collection or a field of a type that is not borrow-holding, or kept past
its block.
Those places are what "escapes" means: `a closure that escapes cannot
capture `v`, a borrow`. A closure that captures only by move or by
copy holds no borrow and may go anywhere. A function cannot return a
closure, since its type cannot be written.

```rust
struct Holder[F] { f: F }

impl[F: Fn(Word) -> Word] Holder[F] {
    fn call(self, x: Word) -> Word { (self.f)(x) }
}

fn pick(v: [Word], i: Word) -> Word {
    let h = Holder { f: fn(j) v[j] };   // holds v, a borrow, in a local
    h.call(i)
}

fn main() -> Word {
    let v = [4, 5, 6];
    pick(v[..], 1)
}
```

```text
struct Dev { id: Word }

fn main() -> Word {
    let h = {
        let d = Dev { id: 3 };
        Holder { f: fn(j) d.id + j }    // borrows d, which ends here
    };
    h.call(4)
}
```

This is refused with "`h` holds a borrow of `d`, which cannot outlive
its block".

Misuse is refused naming the closure and the trait. A `FnOnce` value
called twice is a use of a moved value (section 8); a closure that
changes a capture is refused where `Fn` is bound; and a closure
capturing a place `inout` while that place is borrowed elsewhere is an
exclusivity error (section 7):

```text
fn twice[F: FnOnce() -> Word](sink f: F) -> Word { f() + f() }
    // refused: f is moved by the first call
let mut n = 0;
apply(fn(x) { n += 1; x }, 1);   // refused: FnMut where Fn is bound
```

## 25. Iteration

**`for` over a slice.** `for d in v` visits the elements of a slice in
order and binds each one as a `let` borrow, so a struct or other
non-`Copy` element is read where it lies, not copied. `for inout d in
v` binds each as an `inout` borrow, which writes through, and borrows
the slice exclusively for the whole loop. `v[a..b]` is as good as a
slice. No iterator object is made: the loop counts the positions
itself. `for i in a..b` counts a `Word`, as in section 5.

```rust
struct Dev { id: Word, free: bool }

fn count_free(devs: [Dev]) -> Word {
    let mut n = 0;
    for d in devs {
        if d.free { n += 1; }
    }
    n
}

fn claim(inout devs: [Dev], id: Word) {
    for inout d in devs {
        if d.id == id { d.free = false; }
    }
}

fn tail_ids(devs: [Dev]) -> Word {
    let mut t = 0;
    for d in devs[1..] { t += d.id; }
    t
}

fn main() -> Word {
    let mut devs = [
        Dev { id: 1, free: true },
        Dev { id: 2, free: true },
        Dev { id: 3, free: false },
    ];
    claim(inout devs[..], 2);
    count_free(devs[..]) + tail_ids(devs[..])
}
```

```text
fn bad(inout devs: [Dev]) {
    for inout d in devs { devs.len(); }  // refused: devs is
}                                        // borrowed exclusively
fn bad2(inout v: [Word]) {
    for d in v { v[0] = 1; }             // refused: v is borrowed
}
```

The binding is a borrow like any other (section 7): it cannot be
stored, returned or moved, and an element borrowed by `for inout`
cannot be reached by another name inside the loop. The borrow is
exclusive or shared for the whole loop, not for one round.

**Slice methods that take a closure** look at each element through a
`let` borrow, the closure's parameter, so nothing is copied and no
borrow is handed back. The `_mut` form gives an `inout` borrow, and the
closure's mode is read from the bound, so `fn(d) d.free = true` needs
no `inout` written.

| Method on `[T]` | Gives |
|-----------------|-------|
| `any(f)`, `all(f)` | `bool`: whether `f` holds for some, or every, element |
| `position(f)`, `rposition(f)` | `Option[Word]`: the first, or the last, index where `f` holds |
| `count(f)` | `Word`: how many elements `f` holds for |
| `for_each(f)` | `()`: calls `f` on each element |
| `for_each_mut(f)` | `()`: calls `f` with each element `inout` |

There is no `find` on a slice: with no reference to one element to
hand back, it would give what `position` gives. The function `find`
looks for a text in a text (section 30).

```rust
struct Dev { id: Word, free: bool }

impl Dev {
    fn is_free(self) -> bool { self.free }
}

fn first_free(devs: [Dev]) -> Option[Word] {
    devs.position(fn(d) d.free)
}

fn none_free(devs: [Dev]) -> bool { !devs.any(Dev::is_free) }

fn release_all(inout devs: [Dev]) {
    devs.for_each_mut(fn(d) d.free = true);
}

fn busy(devs: [Dev], limit: Word) -> Word {
    devs.count(fn(d) !d.free && d.id < limit)
}

fn main() -> Word {
    let mut devs = [Dev { id: 1, free: false }, Dev { id: 2, free: true }];
    let a = first_free(devs[..]).unwrap_or(-1);
    let b = busy(devs[..], 5);
    release_all(inout devs[..]);
    if none_free(devs[..]) { 100 } else { a + b }
}
```

**`Option` and `Result` helpers** take closures. Those on `sink self`
give the closure the payload by value, those on `self` a `let` borrow
of it:

| Method | On | The closure | Gives |
|--------|----|-------------|-------|
| `map(f)` | both | takes `T` | `Option[U]`, `Result[U, E]` |
| `and_then(f)` | both | takes `T`, gives the same kind | the closure's result |
| `is_some_and(f)` | `Option` | borrows `T` | `bool` |
| `is_none_or(f)` | `Option` | borrows `T` | `bool`, `true` for `None` |
| `filter(f)` | `Option` | borrows `T` | `Option[T]`, `None` unless `f` holds |
| `unwrap_or_else(f)` | both | takes nothing, or the `E` | the payload or the closure's value |
| `ok_or_else(f)` | `Option` | takes nothing | `Result[T, E]` |
| `map_err(f)` | `Result` | takes `E` | `Result[T, E2]` |

```rust
fn lookup(v: [Word], x: Word) -> Option[Word] {
    v.position(fn(e) e == x)
}

fn tripled(v: [Word], x: Word) -> Option[Word] {
    lookup(v, x).map(fn(i) i * 3)
}

fn checked(v: [Word], x: Word) -> Result[Word, Word] {
    lookup(v, x).ok_or_else(fn() -1)
}

fn doubled_err(r: Result[Word, Word]) -> Result[Word, Word] {
    r.map_err(fn(e) e * 2)
}

fn main() -> Word {
    let v = [5, 6, 7];
    let a = tripled(v[..], 6).unwrap_or(0);
    let b = doubled_err(checked(v[..], 9)).unwrap_or(0);
    a + b
}
```

**`Iterator`** is a trait in the prelude (section 17) with one required
method, and yields owned values:

```text
trait Iterator {
    type Item;
    fn next(inout self) -> Option[Self::Item];
}
```

`for x in it` runs over any value whose type implements `Iterator`,
taking it by value and calling `next` until it gives `None`. A type
may implement it, in the module that declares the type (section 14):

```rust
struct Countdown { n: Word }

impl Iterator for Countdown {
    type Item = Word;
    fn next(inout self) -> Option[Word] {
        if self.n == 0 { return None; }
        self.n -= 1;
        Some(self.n)
    }
}

fn main() -> Word {
    let c = Countdown { n: 4 };
    let mut t = 0;
    for x in c { t += x; }                   // 3 + 2 + 1 + 0
    t
}
```

The prelude has these iterators:

- **`Range`**, which `a..b` is when a method is called on it, as in
  `(a..b).sum()`, or when it is the subject of a `for`. A range stays
  out of other places (section 4);
- **`Copied[T]`**, from `v.copied()` on a slice of a `Copy` type,
  yielding a copy of each element. It holds the slice, so it is
  borrow-holding (section 26);
- **`Indices`**, from `v.indices()`, yielding `0` to `v.len() - 1`.

and these methods on `Iterator`, written in Tryst with default bodies,
not Rust's whole library:

| Method | Gives |
|--------|-------|
| `map(f)`, `filter(f)` | an iterator of the closure's values, or of the items it holds for |
| `enumerate()` | an iterator of `(Word, Item)` pairs |
| `take(n)` | an iterator of the first `n` items |
| `sum()` | `Self::Item`, the total, where `Self::Item: Sum` |
| `max()`, `min()` | `Option[Self::Item]`, where `Self::Item: Ord` |
| `count()` | `Word`: how many items are left |
| `all(f)`, `any(f)` | `bool`, stopping at the first item that decides |
| `position(f)`, `find(f)` | `Option[Word]`, the index, and `Option[Item]` |

`Sum` is a prelude trait, `trait Sum { fn zero() -> Self; fn add(self,
other: Self) -> Self; }`, implemented for `Word`, so `sum` adds items
from `zero()`. It is an ordinary trait: a program may implement it for
its own type. `max` and `min` compare with `Ord`'s comparison
(section 15).

`map`, `filter`, `enumerate`, `take`, `sum`, `max`, `min` and `count`
take the iterator by `sink` and use it up. `all`, `any`, `position` and
`find` take it `inout`, so what they leave unvisited can be read on. The
closure of `filter` and `find` borrows the item, and the others' take it
by value. An adapter keeps its closure in the iterator it gives back,
and that iterator is borrow-holding when the closure captures a borrow
(section 26), so a closure given to `map` or `filter` may look at a
borrowed slice, and the result is held in a local.

```rust
fn evens(n: Word) -> Word {
    (0..n).filter(fn(i) i % 2 == 0).sum()
}

fn first_big(v: [Word]) -> Option[Word] {
    let mut it = v.copied();
    it.find(fn(x) x > 100)
}

fn weighted(v: [Word]) -> Word {
    let mut t = 0;
    for p in v.copied().enumerate() { t += p.0 * p.1; }
    t
}

fn largest(v: [Word]) -> Option[Word] { v.copied().max() }

fn above(v: [Word], w: [Word]) -> Word {
    v.copied().filter(fn(x) x > w[0]).count()   // the closure holds w
}

fn main() -> Word {
    let v = [3, 150, 9];
    evens(10) + first_big(v[..]).unwrap_or(0) + weighted(v[..])
        + largest(v[..]).unwrap_or(0) + above(v[..], v[..1])
}
```

## 26. Borrow-holding types

Sections 7 and 19 say a borrow cannot be stored. That stands, with one
widening: a type that holds a slice, or a closure that captures a
borrow, may exist, as long as it stays where the borrow could not
dangle. Such a type is **borrow-holding**, and it is never written:
the compiler infers it, as it infers `Sync` (section 23).

- A slice is borrow-holding.
- A struct, enum or tuple is borrow-holding when a field, a variant's
  payload or an element is.
- A closure is borrow-holding when it captures a borrow (section 24).
- A generic type is borrow-holding when a type argument is, so
  `Option[Copied[Word]]` is.

A borrow-holding value lives in a local until the end of its block, as
a projection does (section 7). It may be passed to a call as a `let`,
`inout` or `sink` argument, and stored in a field of a type that is
itself borrow-holding, which makes that value borrow-holding. It is
never put in a field of a type that is not borrow-holding, in a
collection (an array, a `Vec` or a `Box`), returned (but see below), or
assigned to a binding declared outside its block. Of these, the first
needs no case of its own: a type with such a field is borrow-holding,
and so the rule is about where that type may go. Its borrows are live
from the value's making to its last use, so the places it borrows
follow section 7's exclusivity, and `inout` ones stay out of reach.

```rust
struct Window { rows: [Word], at: Word }  // holds a slice

impl Window {
    fn get(self) -> Word { self.rows[self.at] }
}

fn read(v: [Word]) -> Word {
    let w = Window { rows: v[1..4], at: 0 };   // ends with the block
    w.get()
}

fn sum_copied(v: [Word]) -> Word {
    let it = v.copied();                    // Copied[Word] holds v
    let mut t = 0;
    for x in it { t += x; }
    t
}

// fn leak(v: [Word]) -> Window {           // refused: Window holds
//     Window { rows: v, at: 0 }            // v, a borrow, and is not
// }                                        // returned by a from

fn main() -> Word {
    let v = [1, 2, 3, 4, 5];
    read(v[..]) + sum_copied(v[..])
}
```

**Writes the caller cannot see.** A parameter, or a closure's capture,
is a place its caller or maker owns, so a borrow-holding value is never
assigned to one: the caller would not see the borrow. Generic code
cannot see one either, since a type parameter holds no borrow until it
is instanced, and nor can a call of a value whose body is not known
here (a type parameter with an `Fn` bound, or a closure written in
generic code). So at a call of such code, each `inout` argument of a
borrow-holding type is taken as assigned each `sink` argument that
holds a borrow: the rules above apply at the call, and the place holds
those borrows from there on. With `fn put[T](inout h: T, sink x: T)`,
`put(inout w, W { v: b[..] })` is refused where `w = W { v: b[..] }`
would be, and otherwise `w` holds `b`.

**Returning one.** A function may return a borrow-holding value in one
way: it says so with `from`, as section 19 does for a slice, and
the result is a block-local borrow of that parameter:

```text
impl[T: Copy] [T] {                    // the prelude's v.copied()
    fn copied(self) -> Copied[T] from self
}
```

A value that arrives through a `sink` parameter and is returned inside a
new one carries its borrows with it, which is how an adapter returns
the iterator it was given: `map(sink self, f)` gives a `Map` that holds
`self` and `f`. The caller sees a borrow-holding result, and the same
rules bind it. The errors name the value and the borrow it holds:
`Window` holds a borrow of `v`, so it cannot be returned, and `w` holds
a borrow of `a`, which cannot outlive its block.

## 27. Crates

A program is one crate: the file given to the compiler is its root, and
its `mod`s and `use`s reach the files below it (section 6). It may use
others, each named on the command line, and each its own root:

```text
detrytus tryst main.tst --crate tryfs=tryfs/lib.tst \
    --crate fsd=fsd/lib.tst
```

`--crate NAME=PATH` is repeatable. `NAME` is an identifier that is not
a keyword and not a name the root module has: a root `mod tryfs;` and
a crate `tryfs` together are an error naming both. Nor is it `_`, a
register name, `Self`, `tryst` (which begins the compiler's own
symbols), `prelude`, `builtin`, a built-in name such as `Word`, or a
name the prelude declares such as `Option`, so that naming a crate never
changes what a name means. The path is the crate's root file. The
command names every crate once, and a crate names the ones it uses with
`use`, so `fsd` above may say `use tryfs::fs::Fs;` while `main.tst` need
not.

```text
// in main.tst, or in fsd's own files
use tryfs::fs::Fs;               // a pub item of a crate's module

fn open(inout fs: Fs) -> Word {
    tryfs::fs::mounted(fs)       // the same, by its path
}
```

A path whose first name is a crate's reaches that crate's `pub` items
from its root, `NAME::module::item`; a crate's own `use`s and paths
start at its own root, as the program's start at its own. `pub` is the
boundary between crates as between modules: a private item or field is
out of reach, and an `impl` with no trait stands in its type's own
crate. Coherence (section 14) holds across them: an `impl` stands in the
module that declares the trait or the type, so a crate cannot give
another crate's type another crate's trait.

**Symbols.** Every symbol a crate defines is prefixed with its name and
`$`, so `tryfs$fs.Fs.new` is the function `Fs::new` of module `fs` in
crate `tryfs`, and a crate's statics and generic instances are prefixed
likewise. The program's own symbols keep the form of section 6. Two
crates, or a crate and the program, may therefore define one name:
a `fn find`, a `struct Node` and a `static` of the same name in each
link, and each call reaches its own. An `extern fn` is the assembly
symbol it names whichever crate says it, so two crates declaring one
`extern fn` declare one function. A crate's functions, as the
prelude's (section 17), are code only where something calls them, its
statics are data only where emitted code names them (section 9), and
its tests run only when it is itself the program compiled.

**What stays refused.** `extern crate foo;`, a path from `std`, `core`
or `alloc`, and a `use` whose first name is neither a module of the
root nor a crate named on the command line are refused as before, with
a plain error that says a crate is named with `--crate NAME=PATH`
(section 12).

## 28. A server section

```text
detrytus tryst fsd/lib.tst --crate tryfs=tryfs/lib.tst \
    --section fs -S -o fsd.s
```

`-S` writes assembly, to standard output or to `-o FILE`; with a `.dti`
output it is refused, since an image needs start code. With
`--section PREFIX` it writes a **section**: code and data that an
assembly program includes as a part of itself, not a program of its own.
`--section` is valid only with `-S`, and not with `--test`; with
`--checks` a section runs its debug asserts (section 9), so a server
can be built with its checks on while its tests run in a test image. A
section differs from a program's assembly in four ways:

- no start code: no `_start`, `putc` or `tryst_panic`, since the host
  provides them (a section's own `panic` calls `tryst_panic`, which the
  host must define);
- no test runner;
- every symbol the program defines, functions, instances and statics,
  begins with `PREFIX$`, so a crate's `tryfs$`-prefixed names become
  `fs$tryfs$..`; `extern fn` and `extern static` names are left as
  written, since they are the host's;
- the `pub fn` items of the root module are kept even when nothing
  calls them, since they are the section's entries: with the prefix
  `fs`, a root `pub fn serve(..)` is the symbol `fs$serve`. An entry
  cannot be generic, since the host calls it by its symbol: a generic
  root `pub fn` is an error, and so is a section with no root `pub fn`
  at all. A function that is not `pub`, and a prelude function nothing
  calls, is code only where it is called, as in a program.

Statics go in the section's data, as they do in a program, except that
a static of zeros is stored in the section too (a `.zero` of its size),
since the host owns the memory map and has no room set aside for it.
Only the statics that are part of the output count (section 9): a
crate's static that no emitted code names is not in the section, so a
server that links a crate with a large test model does not carry it.
The compiler's own labels are under the prefix as well: a `DWord`
division's helper is `fs$tryst$ddiv`, a string literal's data
`.fs$tryst$str$1`. A section needs the host to define `tryst_panic` (and
the `extern` names it declares) and to set `sp` before it calls an
entry; abi.md's calling convention does the rest. An `extern static` is
how a section reaches data that the host defines:

```text
extern fn syscall(n: Word, a: Word, b: Word) -> Word;
extern static BUF: [Word; 243];       // the host's buffer, by its name

pub fn serve(n: Word) -> Word {
    unsafe {
        // SAFETY: the host provides BUF, 243 words, and syscall.
        BUF[0] = n;
        syscall(1, n, 0)
    }
}
```

`extern static NAME: T;` declares data defined in assembly under that
name, as `extern fn` declares code (section 6). It is read and written
only in `unsafe`, as a `static mut` is (section 9), and has no
initialiser. Its type is an array or a primitive, whose layout abi.md
gives.

## 29. Dropping

A value whose owner goes out of scope is **dropped**: its destructor
runs, then its parts are dropped. A type gives itself a destructor by
implementing `Drop`, in the module that declares the type:

```text
trait Drop { fn drop(inout self); }
```

```rust
static mut LOG: Word = 0;

struct Noisy { id: Word }

impl Drop for Noisy {
    fn drop(inout self) {
        // SAFETY: one hart, and nothing else holds LOG here.
        unsafe { LOG = LOG * 10 + self.id; }
    }
}

fn keep(sink n: Noisy, yes: bool) -> Option[Noisy] {
    if yes { return Some(n); }
    None                             // n is dropped
}

fn work() {
    let a = Noisy { id: 1 };
    let mut b = Noisy { id: 2 };
    b = Noisy { id: 3 };             // drops 2
    keep(a, false);                  // a moves in, and keep drops 1
    let c = Noisy { id: 4 };
    drop(c);                         // drops 4 now
}                                    // drops 3

fn main() -> Word {
    work();
    // SAFETY: work has returned.
    unsafe { LOG }                   // 2143
}
```

**What owns a value.** A local, a `sink` parameter, a binding of a
pattern or a `for` that took its value over, a closure for what was
moved into it, and a temporary. A `let` or `inout` parameter, a
projection and what a raw pointer points at own nothing, and a `static`
is never dropped, since a program never leaves its scope.

**When.** At the end of the scope, on every way out of it: its end,
`return`, `?`, `break` and `continue`. Never on a panic, which aborts
(section 9).

**In what order.** Locals are dropped last declared first, then
parameters last first. In one value its own `drop` runs first, then its
fields, its elements or its live variant's payload are dropped, in the
order they are declared.

**What was moved away is not dropped.** A value moved on some paths and
not on others is dropped where it was not moved: the compiler keeps a
flag, which costs a tryte and a test, and only for such a value. A
value with a part moved out drops the parts that are left.

**Assignment.** `x = e`, `s.f = e`, `v[i] = e` and `*p = e` work out
`e`, drop the old value, then store the new one. A place that holds no
value, not yet assigned or moved out of, has none to drop. A `static
mut` always holds one. An `extern static` may not, so one whose type
needs dropping is refused.

**Temporaries** are dropped at the end of their statement, last made
first. In the condition of an `if` or a `while`, that is before the
branch; in the subject of a `match`, `if let` or `while let`, after the
arm; in the last expression of a block, before the block's locals. One
that a statement leaves behind when it returns early is dropped then:
in `f(make(), other()?)` the first argument is dropped when the `?`
returns, and so are the fields already made of a half-made literal.
`let _ = e;` and `e;` drop the value at once.

A view of a temporary that needs dropping is no value for a block or an
arm to give, since the temporary is dropped at its end:
`see({ make()[..] })` is an error, and `see(make()[..])` is not.
Nor may a `let` name a part of one: `let (x, n) = make()[0];` is an
error, and `match make()[0] { (x, n) => .. }` is not.

**Dropping early** is `drop(x)`, a function of the prelude with an
empty body and a `sink` parameter. `drop` as a method is not called:
`x.drop()` and `Drop::drop(inout x)` are refused, since the value would
be dropped again at the end of its scope. `Drop` is no bound either:
every type can be dropped, so `T: Drop` would say nothing.

**A `Box` of a `Box`** and so on is dropped by recursion, which uses
stack for each level. A list of boxes a million long is better dropped
by a loop that takes one off at a time.

These are refused:

- moving a part out of a value whose type implements `Drop`;
- `Drop` on a `Copy` type, or `#[derive(Copy)]` or `#[derive(Clone)]`
  on a type with one: a copy would be dropped too;
- an `impl` for some instances of a type only, `impl Drop for
  Pair[Word]`: write `impl[T] Drop for Pair[T]`. Its bounds are those
  the type is declared with, `impl[K: Ord] Drop for Map[K]` for a
  `struct Map[K: Ord]`, and no others;
- `Drop` on a type that holds a borrow, or on an instance that does:
  its `drop` would read the borrow at the end of the block, after the
  last use the exclusivity check goes by (section 26);
- a value that needs dropping as a `sink` argument of an `extern fn`,
  which could not drop it.

A generic function drops what it owns at each instance: nothing where
the type needs none, and there it has no flag and no code for it.

## 30. The heap

`Vec[T]` is a row of values that grows, `String` is text that grows,
and `Box[T]` is one value behind a pointer, which lets a type hold
itself. Each owns its memory and frees it when dropped. They are in the
prelude, written in Tryst.

```rust
struct Item { name: String, n: Word }

fn main() -> Word {
    let mut items: Vec[Item] = Vec::new();
    items.push(Item { name: String::of("ax"), n: 3 });
    items.push(Item { name: String::of("awl"), n: 1 });
    items.push(Item { name: String::of("saw"), n: 2 });
    items[0].n += 4;                     // in place: 7
    items[0].name.append("es");          // axes
    items[..].sort_by(fn(a, b) a.n <=> b.n);   // awl, saw, axes
    items.retain(fn(i) i.n != 2);        // awl, axes
    let mut t = 0;
    for i in items[..] { t = t * 100 + i.n * 10 + i.name.len(); }
    t                                    // 13, then 74
}
```

**Elements are places.** On a `Vec`, `v[i]`, `v[a..b]` and `v[..]` are
places in the `Vec`, checked as an array's are: `v[i].f = e`, `inout
v[i]` and `match v[i]` work, and while a view of `v` is live nothing
changes `v`, so nothing moves its elements. On a `Box`, `*b` is its
contents, a place like a field of `b`, with no `unsafe`. This is for
these types alone: a program's own type does not index (section 12).
As with an array, nothing that is not `Copy` is moved out by `v[i]`,
nor out of `*b`: `Box::into_inner` gives up the box. A box in a box is
dropped by recursion (section 29), so a list of them long enough
overflows a small stack.

**A `Vec` is not a slice** until it is viewed: `f(v[..])`,
`v[..].position(..)`, `for x in v[..]`. The compiler does not do it
unasked, and its error says to write `v[..]`.

**A collection holds no borrow** (section 26): a `Vec` or a `Box` of a
slice, or of a type that holds one, is refused.

**A `String` stays text.** `s[i]` is a tryte to read and `s[a..b]` a
`[Tryte]` to read; neither can be changed through. A cut inside a
character of two trytes (section 10) panics with `not a character
boundary`, and `push` of a number that is no character (below 0, past
U+10FFFF, or U+D800 to U+DFFF) with `not a character`. What `of` and
`append` are given is taken to be text, as any `[Tryte]` is.

**Out of memory** panics with `out of memory`, and so does asking for
more than an address reaches. A program that has to outlive that asks
first: `v.try_reserve(n)` makes memory for `n` more values, or gives
`false` and leaves `v` as it was. After `true`, `n` pushes or an
`append` of `n` need no more memory. It asks for what a push would, twice
what there was at least, so `false` can come while there is memory for
`n` and not for twice as many.

| `Vec[T]` | Does |
|----------|------|
| `Vec::new()` | an empty one, with no memory |
| `Vec::of(s: [T])` | a copy of a slice, `T: Copy` |
| `len(self)`, `is_empty(self)` | how many it holds |
| `capacity(self) -> Word` | how many it has memory for |
| `last(self) -> Option[T]` | a copy of the last, `T: Copy` |
| `try_reserve(inout self, n: Word) -> bool` | makes memory for `n` more, or gives `false` |
| `push(inout self, sink x: T)` | adds one at the end |
| `pop(inout self) -> Option[T]` | takes the last |
| `insert(inout self, i: Word, sink x: T)` | puts one at `i`, moving the rest up |
| `remove(inout self, i: Word) -> T` | takes out `i`, moving the rest down |
| `truncate(inout self, n: Word)` | drops all past the first `n` |
| `append(inout self, s: [T])` | adds a copy of a slice, `T: Copy` |
| `retain(inout self, inout f)` | keeps those `f` holds for, drops the others |

| `[T]`, so a view of a `Vec` too | Does |
|-----|------|
| `sort_by(inout self, inout f)` | sorts by `f(a, b)`, a `Trit` as `<=>` gives; equal ones keep their order |
| `swap(inout self, i: Word, j: Word)` | exchanges two |
| `reverse(inout self)` | the last first |
| `same(self, other: [T]) -> bool` | equal length and elements, `T: Eq` |

| `String` | Does |
|----------|------|
| `String::new()`, `String::of(s: [Tryte])` | an empty one; a copy of a text |
| `len(self)`, `is_empty(self)` | in trytes |
| `clear(inout self)` | makes it empty |
| `push(inout self, c: Word)` | adds the character of code point `c` |
| `append(inout self, s: [Tryte])` | adds a text |
| `as_str(self) -> [Tryte] from self` | all of it, as `s[..]` |

| `Box[T]` | Does |
|----------|------|
| `Box::new(sink x: T)` | puts a value on the heap |
| `into_inner(sink self) -> T` | takes it back |

| Function | Does |
|----------|------|
| `compare_text(a: [Tryte], b: [Tryte]) -> Trit` | orders two texts by code point |
| `starts_with(s: [Tryte], p: [Tryte]) -> bool`, `ends_with` | whether the text `s` begins, or ends, with the text `p` |
| `find(s: [Tryte], p: [Tryte]) -> Option[Word]` | where the text `p` first is in `s`; 0 for an empty one |
| `trim(s: [Tryte]) -> [Tryte] from s` | a text without the spaces, tabs, newlines and carriage returns (13: there is no `'\r'`) at its ends |
| `parse_word(s: [Tryte]) -> Option[Word]` | a whole decimal number, with `-` or not; `None` for anything else, or past a `Word` |
| `replace(inout at: T, sink x: T) -> T` | stores `x`, gives what was there |
| `swap(inout a: T, inout b: T)` | exchanges two values |
| `take(inout self) -> Option[T]`, on `Option[T]` | gives what was there, leaves `None` |

`starts_with`, `ends_with`, `find` and `trim` keep to whole characters.
The second tryte of a character of two (section 10) can be the number a
space has, as in `"⚒"`, and that is no space: a match begins only where
a character does.

**A map** holds values, each found by its key, and keeps them in the
order of the keys. An index from one of its functions is one into
`keys()` and into `values()`, until a key is put in or taken out:

```text
let mut uses: OrdMap[String, Word] = OrdMap::new();
...
let i = uses.slot(String::of(name), 0);  // there, or put in at 0
let n = uses.values_mut();
n[i] += 1;
```

| `OrdMap[K, V]`, `K: Key` | Does |
|----------|------|
| `OrdMap::new()` | an empty one, with no memory |
| `len(self)`, `is_empty(self)` | how many it holds |
| `find(self, k: K) -> Option[Word]` | the index of `k` |
| `find_text(self, k: [Tryte]) -> Option[Word]` | the same on `OrdMap[String, V]`, with no `String` made |
| `search(self, inout f) -> Result[Word, Word]` | the index of the key `f(key)` is `Trit::Zero` for, or where one would go; `f` says how a key lies to the one looked for, as `key.order(k)` does |
| `insert(inout self, sink k: K, sink v: V) -> Option[V]` | puts `v` at `k`, gives what was there |
| `slot(inout self, sink k: K, sink v: V) -> Word` | the index of `k`, put in with `v` if it was not there |
| `remove(inout self, k: K) -> Option[V]` | takes it out |
| `keys(self) -> [K] from self`, `values(self) -> [V] from self` | all of them, in the order of the keys |
| `values_mut(inout self) -> [V] from self` | the values, to change |

`Key` is a trait with one method, how a key lies to another:

```text
trait Key { fn order(self, other: Self) -> Trit; }
```

It is implemented for `Word`, `Tryte`, `String` (as `compare_text` has
it) and a pair of keys, the first deciding first. A program implements
it for its own types:

```text
impl Key for Label {
    fn order(self, other: Label) -> Trit {
        match self.file <=> other.file {
            Trit::Zero => compare_text(self.name[..], other.name[..]),
            t => t,
        }
    }
}
```

Where a key is there already, `insert` and `slot` keep that one and drop
the one they are given. The keys cannot be changed in place, since their
order could then be wrong. A set is an `OrdMap[K, ()]`: `()` needs no
memory.

A lookup in a map of N takes about log N comparisons, base 2. Putting a
key in or taking one out also moves every key and value after it.

The comparisons of section 15 are not for these types: `==` on a slice,
a `Vec` or a `String` is refused, and so is `#[derive(Eq)]` on a type
with one, naming the field. Compare elements with `same` and text with
`compare_text`. By tryte a character past 9,841 would come before `A`,
since its first tryte is negative; `compare_text` puts it after, in the
order its UTF-8 bytes have. None of the three is `Clone`:
`Vec::of(v[..])` and `String::of(s[..])` say that a copy is made.

**The builtins underneath**, for a library that keeps values in memory
of its own. All are `unsafe`, and `T` is what the pointer points at:

| Builtin | Does |
|---------|------|
| `take(p: *const T) -> T` | moves the value out; the memory then holds none |
| `put(p: *mut T, sink v: T)` | stores without dropping what was there |
| `copy(to: *mut T, from: *const T, n: Word)` | moves `n` values, overlapping or not (`tmove`) |
| `size(p: *const T) -> Word` | the trytes from one `T` to the next, a constant |
| `slice(p: *const T, n: Word) -> [T]` | a view of `n` values, only as the result of a function with `from` |

`take`, `put` and `copy` are refused where `T` holds a borrow, at the
program's own call when a library's code is what moves it: they put a
value where the exclusivity check does not follow its borrows. So
`replace`, `swap` and `Option::take` do not take such a value either.
Other `unsafe` code that copies a `T` through a pointer has the same
duty, and there nothing checks it.

A view that `slice` makes of `builtin::addr` of a parameter's field must
not outlive a parameter that was passed by value (section 22): a
`from self` method of a one-word struct cannot give a view of `self`.

**The allocator** is part of the library, over memory that only grows.
It is code only in a program that uses the heap. A free small block, of
up to 486 trytes, is in a list of its size, where one asked for is
found at once. If there is none it is cut from a piece of 4,374, so a
program that makes one has a heap of that at least. Larger free blocks
are in one list by address, joined to their neighbours, and the first
that fits is taken. A free small block serves only its own size until
memory runs out. Then all of them are joined to what is free around
them, and what was asked for is tried again before it is refused.

It asks its target for one thing, a function

```text
tryst_brk(end: Word) -> Word
```

that makes memory reach the address `end` and gives where memory now
ends, or a negative number when it cannot; 0 only asks. On the bare
machine memory runs from the end of the program to the end of RAM. In
a section (section 28) the host defines `tryst_brk`.

## 31. Text

```rust
struct Point { x: Word, y: Word }

impl Show for Point {
    fn show[W: Writer](self, inout w: W) {
        write(inout w, "({}, {})", self.x, self.y);
    }
}

fn main() -> Word {
    let p = Point { x: 3, y: -4 };
    println("{:>4}|{:03}|{}", 42, -7, p);   //   42|-07|(3, -4)
    let s = format("{}{}", p, "!");
    s.len()                                 // 8
}
```

**The forms** take a format, a string literal, and a value for each
`{}` in it:

| Form | Gives |
|------|-------|
| `format(lit, ..)` | a `String` |
| `write(inout w, lit, ..)` | writes to `w`, a `Writer` |
| `print(lit, ..)`, `println(lit, ..)` | writes to the output, `println` with a newline after |
| `eprint(lit, ..)`, `eprintln(lit, ..)` | the same to the errors |

They are built into the compiler, which checks the format against the
values. A module's own item of one of these names hides the form, as
with any name of the prelude.

| In a format | Writes |
|-------------|--------|
| `{}` | the next value |
| `{:>N}` | the next value, a `Word` or a `Tryte`, with spaces before it to a width of `N` |
| `{:0N}` | the same with zeros, after the sign |
| `{{`, `}}` | a brace |

There are no others. A number longer than its width is written whole.
Each value is worked out once, left to right, before anything is
written, and is borrowed as a `let` parameter would.

**What can be written** implements `Show`: `bool` (`true`, `false`),
`Trit`, `Tryte` (as a number), `Word`, `DWord`, `Float`, `String`, and
`Box[T]` and `Vec[T]` (`[1, 2]`) of what does. A form also takes a
`[Tryte]`, as text, though no slice implements a trait. Numbers are in
decimal. A `Float` is written with the fewest digits that read back as
itself.

```text
trait Writer { fn write(inout self, s: [Tryte]); }
trait Show   { fn show[W: Writer](self, inout w: W); }
```

A program implements `Show` for its own types, as above, and `Writer`
for a place of its own to write to. `write` gives no error, so that
`show` has none to pass on: a writer that can fail keeps its first
error, and gives it when it is asked. `String` is a `Writer`.

**Printing** gathers one form's text in a buffer of 243 trytes and
writes it when that is full and at the end, so a short line is one
write. An error is dropped: a program that must know uses a writer of
its own. It asks its target for a function

```text
tryst_write(stream: Word, p: *const Tryte, n: Word)
```

that writes all `n` trytes at `p` to stream 1, the output, or 2, the
errors. On the bare machine both are the console; in a section (section
28) the host defines `tryst_write`.
