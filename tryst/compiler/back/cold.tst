// The blocks that end in a panic, taken out of the way (`cold_blocks` in
// alloc.rs).

use line::change_targets;
use line::each_target;
use line::Body;
use line::Line;
use ops;
use ops::LABEL;
use ops::TEXT;

const NEAR: Word = -2;

// Takes them out of `body` and gives them. A cold block is a label, or a
// run of them, that control only jumps to, then straight-line code
// ending in a call that never returns. Placed after the return, the code
// that returns runs on without jumping over them. Blocks of the same
// code are kept once, since each copy of a small function brings its
// own. One that a `br3` reaches stays: its reach is short, and it was
// placed within it. `labels` is -1 by name, before and after.
pub fn take(inout body: Body, inout labels: Vec[Word]) -> Vec[Line] {
    let mut cold: Vec[Line] = Vec::new();
    for l in body.lines[..] {
        if l.op == ops::BR3 { each_target(l, body.tables[..], fn(t) labels[t] = NEAR); }
    }
    let mut same: OrdMap[Word, Word] = OrdMap::new();   // by hash: the last block of it
    let mut blocks: Vec[Block] = Vec::new();
    let mut gone: Vec[Word] = Vec::new();       // the labels of those not kept
    let n = body.lines.len();
    let mut to = 0;
    let mut fallen = true;          // whether control goes on to line i
    let mut i = 0;
    while i < n {
        let l = body.lines[i];
        let end = if l.op == LABEL && !fallen { end(body.lines[..], i, labels[..]) } else { -1 };
        if end < 0 {
            if l.op != TEXT { fallen = ops::falls(l.op); }
            body.lines[to] = l;
            to += 1;
            i += 1;
            continue;
        }
        let block = body.lines[i..end + 1];
        let mut h: Word = 0;
        for l in block {
            if is_code(l) {
                h = h.wrapping_mul(9973).wrapping_add(l.op);
                for k in 0..4 { h = h.wrapping_mul(9973).wrapping_add(l.v[k]); }
            }
        }
        let chain = match same.find(h) { Some(i) => same.values()[i], None => -1 };
        let mut b = chain;
        while b >= 0 && !matches(cold[blocks[b].start..blocks[b].end], block) { b = blocks[b].next; }
        let first = if b >= 0 { blocks[b].label } else { l.v[0] };
        if b < 0 {
            let start = cold.len();
            for l in block { if !l.is_idle() { cold.push(l); } }
            same.insert(h, blocks.len());
            blocks.push(Block { start: start, end: cold.len(), label: first, next: chain });
        } else {
            for l in block {
                if l.op == LABEL {
                    labels[l.v[0]] = first;
                    gone.push(l.v[0]);
                }
            }
        }
        i = end + 1;
    }
    if !gone.is_empty() {
        for k in 0..to {
            change_targets(inout body.lines[k], inout body.tables, fn(t) if labels[t] >= 0 { labels[t] } else { t });
        }
    }
    body.lines.truncate(to);
    for l in body.lines[..] {
        if l.op == ops::BR3 { each_target(l, body.tables[..], fn(t) labels[t] = -1); }
    }
    for t in gone[..] { labels[t] = -1; }
    cold
}

// One kept: where it is in `cold`, and the one before of the same hash.
#[derive(Copy, Clone)]
struct Block { start: Word, end: Word, label: Word, next: Word }

fn is_code(l: Line) -> bool { l.is_op() && !l.is_idle() }

// Whether two hold the same instructions.
fn matches(a: [Line], b: [Line]) -> bool {
    let mut i = 0;
    let mut j = 0;
    loop {
        while i < a.len() && !is_code(a[i]) { i += 1; }
        while j < b.len() && !is_code(b[j]) { j += 1; }
        if i == a.len() || j == b.len() { return i == a.len() && j == b.len(); }
        let (x, y) = (a[i], b[j]);
        if x.op != y.op || !x.v[..].same(y.v[..]) { return false; }
        i += 1;
        j += 1;
    }
}

// The last line of the cold block whose labels start at `start`, or -1.
fn end(lines: [Line], start: Word, labels: [Word]) -> Word {
    let mut code = false;
    for i in start..lines.len() {
        let l = lines[i];
        if l.op == TEXT { continue; }
        if l.op == LABEL {
            if code || labels[l.v[0]] == NEAR { return -1; }
            continue;
        }
        code = true;
        if l.op == ops::CALLNR { return i; }
        if ops::ends(l.op) { return -1; }
    }
    -1
}
