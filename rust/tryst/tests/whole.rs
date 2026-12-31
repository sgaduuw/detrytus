//! One program that uses sections 29 to 31 of docs/tryst.md together, as
//! a small tool would.

mod common;

use common::*;

const TABLE: &str = r#"
extern fn tryst_brk(end: Word) -> Word;

struct Row { name: String, n: Word, notes: Vec[String] }

static mut GONE: Word = 0;

impl Drop for Row { fn drop(inout self) { unsafe { GONE += 1; } } }

impl Show for Row {
    fn show[W: Writer](self, inout w: W) {
        write(inout w, "{:>5} {:04} {}", self.n, self.n, self.name);
        for i in 0..self.notes.len() { write(inout w, " #{}", self.notes[i]); }
    }
}

// The fields of a line: a name, a number and any notes.
fn row(line: [Tryte]) -> Option[Row] {
    let mut fields: Vec[String] = Vec::new();
    let mut start = 0;
    for i in 0..line.len() {
        if line[i] == ' ' { fields.push(String::of(line[start..i])); start = i + 1; }
    }
    fields.push(String::of(line[start..]));
    if fields.len() < 2 { return None; }
    let n = parse_word(fields[1][..])?;
    fields.remove(1);
    let name = fields.remove(0);
    Some(Row { name: name, n: n, notes: fields })
}

fn work(text: [Tryte]) -> Word {
    let mut rows: Vec[Row] = Vec::new();
    let mut bad = 0;
    let mut start = 0;
    for i in 0..text.len() {
        if text[i] != ';' { continue; }
        match row(text[start..i]) {
            Some(r) => rows.push(r),
            None => bad += 1,
        }
        start = i + 1;
    }
    rows[..].sort_by(fn(a, b) {
        match a.n <=> b.n { Trit::Zero => compare_text(a.name[..], b.name[..]), other => other }
    });
    rows.retain(fn(r) r.n != 0);
    let mut total = 0;
    for r in rows[..] { println("{}", r); total += r.n; }
    let last = replace(inout rows[0].name, format("<{}>", total));
    println("{} rows, {} bad, was {}, now {}", rows.len(), bad, last, rows[0].name);
    rows.len()
}

fn main() -> Word {
    let text = "saw 40 old sharp;adze -7;é 40;none;zero 0 x;axe 1234567;z 4x;";
    let before = unsafe { tryst_brk(0) };
    let n = work(text);
    let high = unsafe { tryst_brk(0) };
    assert_eq(work(text), n);
    // The second run fits where the first was, in a piece or two.
    assert_eq(unsafe { tryst_brk(0) }, high);
    assert(high - before > 300 && high - before < 9000);
    // What was used is one block again when memory runs out: with the rest
    // of RAM, up to the last tryte of its last page, it has room for all but
    // the few trytes that rounding takes at each end.
    let end = unsafe { *(-39363 as *const Word) } * 19683 + 9842;
    let mut most: Vec[Tryte] = Vec::new();
    assert(most.try_reserve(end - before - 12));
    unsafe { GONE }
}
"#;

#[test]
fn a_table_from_text() {
    let out = "   -7 -007 adze\n   40 0040 saw #old #sharp\n   40 0040 é\n1234567 1234567 axe\n\
               4 rows, 2 bad, was adze, now <1234640>\n";
    // Five rows are made each time, and each is dropped once.
    assert_eq!(run_on(TABLE, 1, STEPS), (10, out.repeat(2)));
}
