// The function's registers, its frame, and what moves sp (`finish` in
// alloc.rs).

use clean;
use cold;
use colour;
use colour::Coloured;
use fold::fits;
use line::arguments;
use line::has;
use line::is_tracked;
use line::Body;
use line::Line;
use line::COLOURS;
use line::RA;
use line::S0;
use line::SAVED;
use line::SP;
use line::T0;
use line::ZERO;
use merge;
use ops;
use ops::LABEL;
use ops::TEXT;
use spill;
use spill::Made;
use tidy::tidy;

pub struct Func {
    pub ret: Word,              // the label of its return
    pub results: Word,          // words in a0 and a1 at the return
    pub slots: Word,            // words of locals in memory
    pub stack_params: bool,     // some are read from s0
}

const PAGE: Word = 19683;
const MOST: Word = 59049 * 6561;    // the words of all the RAM there is

// Gives each register one of the machine's and builds the frame: the
// lines after the function's label. `labels` is -1 by name, before and
// after.
pub fn finish(f: Func, sink mut body: Body, inout labels: Vec[Word]) -> Result[Body, String] {
    let returns = arguments(f.results);
    // The last made come first.
    let n = body.regs;
    body.rename(fn(r) n - 1 - r);
    let mut made = Made::new(n);
    spill::legalise(inout body, inout made);
    clean::clean(inout body);
    let mut spills = 0;
    let mut saved = 0;
    loop {
        clean::dead_code(inout body, returns, inout labels);
        merge::merge_copies(inout body, returns, inout labels);
        match colour::colour(body, returns, made.base, inout labels) {
            Coloured::All(given, s) => {
                body.rename(fn(r) -1 - given[r]);
                saved = s;
                break;
            }
            Coloured::Spill(these) => {
                if spills > 1000 { return Err(String::of("too many values for the registers and the frame")); }
                spill::spill(inout body, these[..], -3 * (3 + f.slots + spills), inout made);
                spills += these.len();
                spill::legalise(inout body, inout made);
            }
        }
    }
    let cold = cold::take(inout body, inout labels);
    // The return as a label at the end, so that a jump to it from the
    // line before goes. Whether it stays says whether anything jumps to it.
    body.push(LABEL, f.ret, 0, 0);
    tidy(inout body, inout labels);
    let memory = f.slots + spills;
    let pointer = memory > 0 || f.stack_params;
    let marked = !pointer && tail_calls(inout body.lines);
    if marked { tidy(inout body, inout labels); }
    let calls = body.lines[..].any(is_call) || cold[..].any(is_call);
    let frameless = !pointer && !calls && saved == 0;
    // With no frame left, a jump to the return is the return.
    if marked && frameless {
        let end = end_labels(body.lines[..]);
        for inout l in body.lines[..] {
            if l.op == ops::J && end[..].any(fn(e) e == l.v[0]) { l = Line { op: ops::RET, v: [0; 4] }; }
        }
        tidy(inout body, inout labels);
    }
    let n = body.lines.len();
    let jumped = n > 0 && body.lines[n - 1].op == LABEL && body.lines[n - 1].v[0] == f.ret;
    let mut last = n - 1;
    while last >= 0 && body.lines[last].op == TEXT { last -= 1; }
    // Whether control reaches the end: not when that is a tail call.
    let reached = jumped || last < 0 || body.lines[last].op != ops::TAIL;
    let inside = replace(inout body.lines, Vec::new());
    if pointer {
        let words = 2 + memory + count(saved);
        if words > MOST {
            return Err(format(
                "the function's locals need {} trytes of stack, more than {}, 59049 pages",
                words as DWord * 3, MOST * 3));
        }
        enter(inout body, words * 3);
        saves(inout body, ops::SW, saved, memory);
        body.lines.append(inside[..]);
        saves(inout body, ops::LW, saved, memory);
        // Both read before sp rises past them: nothing below it is safe.
        body.push(ops::LW, RA, S0, -3);
        body.push(ops::LW, T0, S0, -6);
        body.push(ops::MV, SP, S0, 0);
        body.push(ops::MV, S0, T0, 0);
        body.push(ops::RET, 0, 0, 0);
    } else {
        // Only ra, if calls change it, and the saved registers, reached
        // from sp.
        let mut keep: Vec[Word] = Vec::new();
        if calls { keep.push(RA); }
        for c in SAVED..COLOURS { if has(saved, c) { keep.push(-1 - c); } }
        let frame = 3 * keep.len();
        if frame > 0 { body.push(ops::ADDI, SP, SP, -frame); }
        for k in 0..keep.len() { body.push(ops::SW, keep[k], SP, frame - 3 - 3 * k); }
        for l in inside[..] {
            if l.op != ops::TAIL {
                body.lines.push(l);
                continue;
            }
            leave(inout body, keep[..]);
            body.push(ops::J, l.v[0], 0, 0);
        }
        if reached {
            leave(inout body, keep[..]);
            body.push(ops::RET, 0, 0, 0);
        }
    }
    // Past the return, in the frame the body made: none of them returns.
    body.lines.append(cold[..]);
    Ok(body)
}

fn leave(inout body: Body, keep: [Word]) {
    let frame = 3 * keep.len();
    let mut k = keep.len();
    while k > 0 {
        k -= 1;
        body.push(ops::LW, keep[k], SP, frame - 3 - 3 * k);
    }
    if frame > 0 { body.push(ops::ADDI, SP, SP, frame); }
}

fn count(saved: Word) -> Word {
    let mut n = 0;
    for c in SAVED..COLOURS { if has(saved, c) { n += 1; } }
    n
}

// A frame with a pointer: ra at -3 from s0, the caller's s0 at -6, the
// locals and spills below, then the saved registers.
fn enter(inout body: Body, frame: Word) {
    probes(inout body, frame);
    if fits(frame) {
        body.push(ops::ADDI, SP, SP, -frame);
        body.push(ops::SW, RA, SP, frame - 3);
        body.push(ops::SW, S0, SP, frame - 6);
        body.push(ops::ADDI, S0, SP, frame);
        return;
    }
    // From the old sp, the new s0, and never below sp.
    body.push(ops::LI, T0, -frame, 0);
    body.push(ops::ADD, SP, SP, T0);
    body.push(ops::SUB, T0, SP, T0);
    body.push(ops::SW, RA, T0, -3);
    body.push(ops::SW, S0, T0, -6);
    body.push(ops::MV, S0, T0, 0);
}

// Stores that touch each page of a frame before sp moves past it: the
// word below sp, then a page lower at a time, then the frame's end. So a
// stack run out faults in the page below it and steps over none.
fn probes(inout body: Body, frame: Word) {
    if frame < PAGE { return; }
    let mut d = 3;
    loop {
        if fits(d) {
            body.push(ops::SW, ZERO, SP, -d);
        } else {
            body.push(ops::LI, T0, -d, 0);
            body.push(ops::ADD, T0, SP, T0);
            body.push(ops::SW, ZERO, T0, 0);
        }
        if d == frame { return; }
        d = (d + PAGE).min(frame);
    }
}

// Stores or loads the saved registers, from s0, or from t0 past an
// immediate's reach: it holds nothing on entry or at the return.
fn saves(inout body: Body, op: Word, saved: Word, memory: Word) {
    let n = count(saved);
    let first = -3 * (3 + memory);
    let near = fits(-3 * (3 + memory + n));
    if !near && n > 0 {
        body.push(ops::LI, T0, first, 0);
        body.push(ops::ADD, T0, S0, T0);
    }
    let mut k = 0;
    for c in SAVED..COLOURS {
        if !has(saved, c) { continue; }
        if near { body.push(op, -1 - c, S0, first - 3 * k); } else { body.push(op, -1 - c, T0, -3 * k); }
        k += 1;
    }
}

// Whether ra is to be kept for it. The Rust takes one that writes two of
// the registers a call may change for a call, a block operation among
// them.
fn is_call(l: Line) -> bool {
    if l.op == ops::CALL { return true; }
    if l.op < ops::TMOVE || l.op > ops::BSUM { return false; }
    let form = ops::form(l.op);
    let mut n = 0;
    for k in 0..3 { if ops::writes(ops::letter(form, k)) && is_tracked(l.v[k]) { n += 1; } }
    n > 1
}

// Marks the calls that only the return follows: each becomes the frame's
// loads and a jump, and what it calls returns to this one's caller. Only
// in a frame with no pointer, so that nothing handed on points into it.
fn tail_calls(inout lines: Vec[Line]) -> bool {
    let end = end_labels(lines[..]);
    let mut marked = false;
    for i in 0..lines.len() {
        if lines[i].op != ops::CALL { continue; }
        let mut n = i + 1;
        while n < lines.len() && !lines[n].is_op() { n += 1; }
        if n == lines.len() || lines[n].op == ops::J && end[..].any(fn(e) e == lines[n].v[0]) {
            lines[i].op = ops::TAIL;
            marked = true;
        }
    }
    marked
}

// The labels only the return follows.
fn end_labels(lines: [Line]) -> Vec[Word] {
    let mut found: Vec[Word] = Vec::new();
    let mut i = lines.len();
    while i > 0 && !lines[i - 1].is_op() {
        i -= 1;
        if lines[i].op == LABEL { found.push(lines[i].v[0]); }
    }
    found
}
