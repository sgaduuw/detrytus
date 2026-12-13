struct Cell { v: Word }
fn take(sink c: Cell) {}
fn main() {
    let x: Word = 1;
    match x {
        _ => {}
        1 => {}
    }
    let c = Cell { v: 1 };
    take(c);
    take(c);
}
