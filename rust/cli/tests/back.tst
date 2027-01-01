// What `a_program` of tryst_tryst.rs gives to both back ends. It is never
// run.

enum Shape { Dot, Line(Word), Box(Word, Word), Ring { r: Float, n: DWord }, Text(String), Many(Vec[Shape]) }

impl Shape {
    fn size(self) -> DWord {
        match self {
            Shape::Dot => 1,
            Shape::Line(n) => dw(n),
            Shape::Box(a, b) => dw(a) * dw(b),
            Shape::Ring { n, .. } => n * 3 - 1,
            Shape::Text(s) => dw(s.len()),
            Shape::Many(all) => {
                let mut sum: DWord = 0;
                for s in all[..] { sum += s.size(); }
                sum
            }
        }
    }
}

fn dw(x: Word) -> DWord { x as DWord }

fn twice(x: Word) -> Word { x + x }

fn day(n: Word) -> String {
    match n {
        0 => String::of("sun"),
        1 => String::of("mon"),
        2 => String::of("tue"),
        3 => String::of("wed"),
        4 => String::of("thu"),
        5 => String::of("fri"),
        6 => String::of("sat"),
        _ => panic("no such day"),
    }
}

fn even(n: Word) -> bool { if n == 0 { true } else { odd(n - 1) } }
fn odd(n: Word) -> bool { if n == 0 { false } else { even(n - 1) } }

fn many(a: Word, b: Word, c: Word, d: Word, e: Word, f: Word, g: Word, h: Word, i: Word, j: Word) -> Word {
    a - b * c + d / 7 - e % 5 + twice(f) * 9 + g * h - i * 27 + j
}

fn mean(all: [Float]) -> Float {
    let mut sum = 0.0;
    for x in all { sum += x * 1.5; }
    sum / all.len() as Float
}

fn main() {
    let mut words: OrdMap[String, Word] = OrdMap::new();
    let mut list: Vec[Word] = Vec::new();
    for i in 0..50 {
        list.push(many(i, 2, i, 4, i, 6, 7, i, 9, twice(i)));
        words.insert(format("{}-{}", day(i % 7), i), i);
    }
    list[..].sort_by(fn(a, b) b <=> a);
    let mut big: [Word; 8000000] = [1; 8000000];          // a frame no immediate holds
    big[list[0].abs() % 8000000] = 5;
    let mut shapes: Vec[Shape] = Vec::new();
    shapes.push(Shape::Ring { r: mean([1.0, 2.5][..]), n: 7 });
    shapes.push(Shape::Text(String::of("text")));
    shapes.push(Shape::Box(big[17], 3));
    if even(list.len()) { shapes.push(Shape::Line(4)); } else { shapes.push(Shape::Dot); }
    println("{} {}", Shape::Many(shapes).size(), words.len());
}
