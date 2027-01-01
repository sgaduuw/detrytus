// Drops copies to themselves, jumps to the next line, branches that go
// nowhere, and code no jump reaches (`tidy` in alloc.rs).

use line::change_targets;
use line::each_target;
use line::next_line;
use line::Body;
use line::Line;
use ops;
use ops::LABEL;
use ops::TEXT;

// `labels` is -1 by name, before and after.
pub fn tidy(inout body: Body, inout labels: Vec[Word]) {
    thread(inout body, inout labels);
    while round(inout body, inout labels) {}
    // `a = b op a` as `a = a op b`, for the compressed form.
    for inout l in body.lines[..] {
        if ops::commutes(l.op) && l.v[0] == l.v[2] && l.v[0] != l.v[1] {
            l.v[2] = l.v[1];
            l.v[1] = l.v[0];
        }
    }
}

// A jump to a jump goes straight to where that one goes.
fn thread(inout body: Body, inout labels: Vec[Word]) {
    let mut met: Vec[Word] = Vec::new();
    let mut onward = -1;            // where the next instruction jumps
    let mut i = body.lines.len();
    while i > 0 {
        i -= 1;
        let l = body.lines[i];
        if l.op == LABEL {
            if onward >= 0 {
                labels[l.v[0]] = onward;
                met.push(l.v[0]);
            }
        } else if l.op != TEXT {
            onward = if l.op == ops::J { l.v[0] } else { -1 };
        }
    }
    if met.is_empty() { return; }
    // Jumps may go round for ever, so no chain is followed for longer
    // than there are jumps.
    for i in 0..body.lines.len() {
        change_targets(inout body.lines[i], inout body.tables, fn(t) {
            let mut at = t;
            for _ in 0..met.len() {
                let next = labels[at];
                if next < 0 || next == at { break; }
                at = next;
            }
            at
        });
    }
    for l in met[..] { labels[l] = -1; }
}

// The label that line `i`'s next one is, or -1.
fn next_label(lines: [Line], i: Word) -> Word {
    let n = next_line(lines, i + 1);
    if n < lines.len() && lines[n].op == LABEL { lines[n].v[0] } else { -1 }
}

// Whether anything changed. What stays moves up over what goes.
fn round(inout body: Body, inout labels: Vec[Word]) -> bool {
    // A label nothing jumps to would keep its neighbours out of a bundle.
    let before = body.lines.len();
    for l in body.lines[..] { each_target(l, body.tables[..], fn(t) labels[t] = 1); }
    body.lines.retain(fn(l) l.op != LABEL || labels[l.v[0]] == 1);
    for l in body.lines[..] { each_target(l, body.tables[..], fn(t) labels[t] = -1); }
    let n = body.lines.len();
    let mut changed = n != before;
    let mut to = 0;
    let mut last = -1;              // the last that stayed and is no comment
    let mut unreachable = false;
    let mut skip = -1;
    for i in 0..n {
        let mut l = body.lines[i];
        if i == skip { continue; }
        if l.op == LABEL {
            unreachable = false;
        } else if l.op != TEXT {
            // `mv a, b` then `mv b, a`: b still holds it.
            let back = l.op == ops::MV && last >= 0 && body.lines[last].op == ops::MV
                && body.lines[last].v[0] == l.v[1] && body.lines[last].v[1] == l.v[0];
            if unreachable || l.is_idle() || back {
                changed = true;
                continue;
            }
            if l.op >= ops::BEQ && l.op <= ops::BGTZ {
                // A branch over a jump: branch on the opposite test.
                let next = next_line(body.lines[..], i + 1);
                let k = l.target();
                if next < n && body.lines[next].op == ops::J && l.v[k] == next_label(body.lines[..], next) {
                    l.op = ops::inverse(l.op);
                    l.v[k] = body.lines[next].v[0];
                    skip = next;
                    changed = true;
                    last = to;
                    body.lines[to] = l;
                    to += 1;
                    continue;
                }
            }
            // A table stays: the `la` before it names it.
            if ops::has_target(l.op) && l.op != ops::JTAB {
                let next = next_label(body.lines[..], i);
                if l.v[l.target()] == next && (l.op != ops::BR3 || l.v[2] == next) {
                    changed = true;
                    continue;
                }
            }
            if !ops::falls(l.op) { unreachable = true; }
        }
        if l.op != TEXT { last = to; }
        body.lines[to] = l;
        to += 1;
    }
    body.lines.truncate(to);
    changed
}
