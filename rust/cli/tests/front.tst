// What `every_kind` of tryst_front.rs gives to both front ends: each kind
// of node and each part of an item at least once. It only has to parse.

/* a comment /* in another */ */
mod other;
pub mod more;
use other::deep::thing;

#[derive(Copy, Clone)]
#[derive(Eq, Ord)]
pub struct Pair[A, B: Ord + other::Shown] where A: Copy, B: Fn(A) -> B { pub a: A, b: B, }
struct Empty {}
enum Shape { Dot, Line(Word, [Tryte]), Box { w: Word, h: Word, }, }
#[derive(Copy)] #[derive(Clone)] enum None_ {}

pub const SIZE: Word = 0t+0- + 0xFf;
const LITERAL: Pair = Pair { a: 1, b: 2 };
const TABLE: [Word; 3] = [1, 2, 3,];
static NAMES: [(Word, Float); 2] = [(1, 2.5e-3), (2, 1.0E+4)];
pub static mut COUNT: DWord = 9;
extern static HOST: [Tryte; 0];
pub extern fn tryst_brk(end: Word, sink p: *mut Tryte) -> *const Word;
extern fn stop();

pub trait Shown {
    type Key;
    fn shown(self) -> String;
    fn twice[T](inout self, x: T) -> (T, T) where T: Copy { (x, x) }
    fn bound[T](x: T) where T: Copy,;
}
unsafe impl Send for Pair {}
impl[A, B] Shown for Pair[A, B] where Pair[A, B]: Copy + FnOnce(A, inout B, sink (A, B)), {
    type Key = A;
    fn shown(sink mut self) -> String { String::new() }
}
impl[T] [T] { pub const fn size(self) -> Word { 1 } }
impl Shape { pub fn of(sink self, inout x: Word, sink y: Word, sink mut z: Word,) -> [Word] from x { x } }

#[test]
fn a_test() {}
const fn constant() -> () { () }
fn from_self[F: FnMut(Word), G: Copy + Fn()](x: [Word]) -> [Word] from x where F: Copy { x }

fn of_self(self_: Word) -> Vec[Word] from self where T: Fn(Vec[Word]) -> Vec[Word] {}

fn main() {
    let a;
    let mut b: Word = 1;;
    let (c, _) = (1, 'x');
    let Shape::Line(n, ..): Shape = s else { return; };
    let Box { w, h: -1..=3, .. } = s else { loop {} };
    let only = 'é' else { panic("") };
    let _ = "a\n\t\0\\\'\"{é😀";
    let 1 | 2 = b else { return };
    let a | b = c;
    a = b + 2 * 3 - -4 / 5 % 6;
    b += 1; b -= 1; b *= 1; b /= 1; b %= 1; b <<= 1; b >>= 1; b &= 1; b |= 1;
    c = a == b && a != b || a < b && a <= b || a > b && a >= b;
    c = (a <=> b) == '+' as Trit;
    c = a | b & c << 1 >> 2;
    c = !true as Word as DWord < 3;
    *p = **q;
    x.4294967295;
    x.y.0.1.z(inout a, b,).w()[1][a..]?.v;
    Vec[Word]::new();
    other::map[Word, [Tryte; 2]]::of[()]();
    let r = S { a: 1, b: T {}, };
    let s = [1; 4]; let t = []; let u = [1, 2,]; let v = (1, 2,);
    for i in 0..10 { continue; }
    for inout x in s[..3] { break }
    for x in .. {}
    while a < b { b = 1..; }
    while let Some(x) = next() { f(x) }
    if a { 1 } else if b { 2 } else { 3 }
    if a { 1 } else if let Some(x) = b { 2 } else if c { 3 } else if let 1 = d { 4 }
    if (S { a: 1 }).a == 1 { }
    unsafe { *p }
    { 1 }
    // In brackets a struct literal needs no parentheses.
    if f(S { a: 1 }, [S { a: 1 }, S { a: 1 }], [S { a: 1 }; S { a: 1 }.a])[S { a: 1 }.a] {}
    while (S { a: 1 }, S { a: 1 }).f(fn() S { a: 1 }, { S { a: 1 } }, match a { 1 => S { a: 1 } }) {}
    if (T { a: S { a: 1 } }) {}
    if { S { a: 1 }.a } == match a { 1 => S { a: 1 }.a } {}
    let mut types: (Vec[Word], Map[Vec[Word], Word], [Vec[Word]], *mut Vec[Word], [Vec[Word]; S { a: 1 }.a]);
    let g = fn(a: Vec[Word]) a as Word < b;
    let g = fn(a, inout b, sink c: Word, sink mut d) a + b;
    let h = fn() { return };
    return f(fn(x) x);
    match a {
        1 => 2,
        -1 | 'a' | 3..=4 if a > b => { 5 }
        true => false,
        false => (return),
        (a, (b, ..), _) => if a { 1 } else { 2 }
        Shape::Dot | Shape::Line(1, _) | Shape::Box { .. } => match b {},
        Shape::Box { w, h: (1, 2), } => unsafe { 1 }
        Shape::Box {} | Shape::Line() => {}
        name => name,
    }
}
