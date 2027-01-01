// Small functions copied over the calls to them (`inline` and
// `inline_candidate` in alloc.rs).

use asm::names::Names;
use clean;
use cold;
use flow::Flow;
use frame::Func;
use line::arguments;
use line::change_targets;
use line::nones;
use line::zeros;
use line::Body;
use line::Line;
use line::A0;
use ops;
use ops::LABEL;
use ops::TEXT;
use tidy::tidy;

// The bodies kept to copy, by the function's name.
pub struct Kept { bodies: OrdMap[Word, Copied], pub copies: Word }

// In `body` a label is its place in `labels`, and v[2] of a `la` of one
// is 1. The last is the return's.
struct Copied { body: Body, labels: Vec[Word] }

impl Kept {
    pub fn new() -> Kept { Kept { bodies: OrdMap::new(), copies: 0 } }

    // Keeps the body of the function `name`, whose return is the label
    // `ret`. `by_name` is -1 by name, before and after.
    pub fn keep(inout self, name: Word, ret: Word, sink mut body: Body, inout by_name: Vec[Word]) {
        let mut labels: Vec[Word] = Vec::new();
        for l in body.lines[..] {
            let defined = if l.op == LABEL { l.v[0] } else if l.op == ops::JTAB { l.v[1] } else { continue; };
            by_name[defined] = labels.len();
            labels.push(defined);
        }
        by_name[ret] = labels.len();
        labels.push(ret);
        for i in 0..body.lines.len() {
            let mut l = body.lines[i];
            change_targets(inout l, inout body.tables, fn(t) by_name[t]);
            if l.op == LABEL {
                l.v[0] = by_name[l.v[0]];
            } else if l.op == ops::JTAB {
                l.v[1] = by_name[l.v[1]];
            } else if l.op == ops::LA && by_name[l.v[1]] >= 0 {
                l.v[1] = by_name[l.v[1]];
                l.v[2] = 1;
            }
            body.lines[i] = l;
        }
        for l in labels[..] { by_name[l] = -1; }
        self.bodies.insert(name, Copied { body: body, labels: labels });
    }

    fn find(self, l: Line) -> Option[Word] {
        if l.op == ops::CALL { self.bodies.find(l.v[0]) } else { None }
    }

    // `body` with a copy of one of these over each call of it, with
    // registers and labels of its own.
    //
    // The caller sets the argument registers just before the call, and
    // the copy's first lines move them to its parameters. The machine's
    // registers do not merge, so the arguments go through new ones
    // instead, where the caller sets them in straight-line code.
    pub fn inline(inout self, sink body: Body, inout names: Names) -> Body {
        if !body.lines[..].any(fn(l) self.find(l).is_some()) { return body; }
        let Body { lines, tables, regs } = body;
        let mut out = Body { lines: Vec::new(), tables: tables, regs: regs };
        for l in lines[..] {
            match self.find(l) {
                None => out.lines.push(l),
                Some(i) => {
                    self.copies += 1;
                    let args = arguments_of(inout out, l.v[1]);
                    copy(self.bodies.values()[i], args, self.copies, inout out, inout names);
                }
            }
        }
        out
    }
}

// Gives each of a call's `n` arguments a new register, if what sets it
// is in the straight-line code just before. By argument, or -1.
fn arguments_of(inout out: Body, n: Word) -> [Word; 6] {
    let mut args: [Word; 6] = [-1; 6];
    let end = out.lines.len();
    let mut run = end;
    while run > 0 && !stops(out.lines[run - 1].op) { run -= 1; }
    for a in 0..n.min(6) {
        let r = A0 + a;
        // Set from the run's first line if that is before anything reads
        // it; or else where it is last written, unless from itself. A
        // function's first call takes the second way: the copies of its
        // parameters read the argument registers first.
        let mut set = -1;
        for i in run..end {
            let (read, write) = has(out.lines[i], r);
            if read || write {
                if !read { set = run; }
                break;
            }
        }
        if set < 0 {
            let mut i = end;
            while i > run {
                i -= 1;
                let (read, write) = has(out.lines[i], r);
                if write {
                    if !read { set = i; }
                    break;
                }
            }
        }
        if set < 0 { continue; }
        let new = out.regs;
        out.regs += 1;
        args[a] = new;
        for inout l in out.lines[set..] {
            let form = ops::form(l.op);
            for k in 0..4 { if ops::is_register(ops::letter(form, k)) && l.v[k] == r { l.v[k] = new; } }
        }
    }
    args
}

// Whether a run of straight-line code cannot go back past it. A call
// that never returns is one: it reads the argument registers, which its
// line does not name.
fn stops(op: Word) -> bool {
    op == LABEL || ops::ends(op) || op == ops::CALL || op == ops::SYS || op >= ops::TMOVE && op <= ops::BSUM
}

// Whether a line reads `r`, and whether it writes it.
fn has(l: Line, r: Word) -> (bool, bool) {
    let form = ops::form(l.op);
    let mut read = false;
    let mut write = false;
    for k in 0..4 {
        let c = ops::letter(form, k);
        if c == 0 { break; }
        if l.v[k] != r { continue; }
        if ops::reads(c) { read = true; }
        if ops::writes(c) { write = true; }
    }
    (read, write)
}

// The `n`th copy of the program.
fn copy(c: Copied, args: [Word; 6], n: Word, inout out: Body, inout names: Names) {
    let mut labels: Vec[Word] = Vec::new();
    for l in c.labels[..] {
        let name = format("{}_{}", names.text(l), n);
        labels.push(names.id(name[..]));
    }
    let mut regs = nones(c.body.regs);
    let mut params = true;
    for l in c.body.lines[..] {
        let mut l = l;
        if l.op == TEXT {
            out.lines.push(l);
            continue;
        }
        // The leading copies from argument registers take the caller's
        // values.
        params = params && l.op == ops::MV && l.v[1] >= A0 && l.v[1] < A0 + 6;
        let arg = if params { args[l.v[1] - A0] } else { -1 };
        let form = ops::form(l.op);
        for k in 0..4 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            let r = l.v[k];
            if !ops::is_register(c) { continue; }
            if r >= 0 {
                if regs[r] < 0 {
                    regs[r] = out.regs;
                    out.regs += 1;
                }
                l.v[k] = regs[r];
            }
        }
        if arg >= 0 { l.v[1] = arg; }
        if l.op == LABEL {
            l.v[0] = labels[l.v[0]];
        } else if l.op == ops::LA && l.v[2] == 1 {
            l.v[1] = labels[l.v[1]];
            l.v[2] = 0;
        } else if l.op == ops::JTAB {
            l.v[1] = labels[l.v[1]];
            let start = out.tables.len();
            for t in c.body.tables[l.v[2]..l.v[2] + l.v[3]] { out.tables.push(labels[t]); }
            l.v[2] = start;
        } else {
            change_targets(inout l, inout out.tables, fn(t) labels[t]);
        }
        out.lines.push(l);
    }
    out.push(LABEL, labels[labels.len() - 1], 0, 0);
}

// The body to keep of a function that can be copied, cleaned up so that
// no copy has to be, and its cost: the instructions other than copies on
// the paths that return. None for one with a call that returns, memory
// in its frame or parameters on the stack.
pub fn candidate(f: Func, body: Body, inout labels: Vec[Word]) -> Option[(Body, Word)] {
    if f.slots > 0 || f.stack_params || body.lines[..].any(fn(l) l.op == ops::CALL) { return None; }
    let mut kept = body.copy();
    clean::clean(inout kept);
    clean::dead_code(inout kept, arguments(f.results), inout labels);
    let cost = cost(kept.copy(), f.ret, inout labels);
    Some((kept, cost))
}

fn cost(sink mut body: Body, ret: Word, inout labels: Vec[Word]) -> Word {
    cold::take(inout body, inout labels);
    body.push(LABEL, ret, 0, 0);
    tidy(inout body, inout labels);
    let flow = Flow::blocks(body, inout labels);
    let exit = flow.count();
    let mut entered = zeros(exit + 1);
    let mut todo: Vec[Word] = Vec::new();
    todo.push(0);
    while let Some(b) = todo.pop() {
        if entered[b] != 0 { continue; }
        entered[b] = 1;
        if b < exit { for s in flow.succs(b) { todo.push(s); } }
    }
    let mut returns = zeros(exit + 1);
    returns[exit] = 1;
    let mut changed = true;
    while changed {
        changed = false;
        let mut b = exit;
        while b > 0 {
            b -= 1;
            if returns[b] == 0 && flow.succs(b).any(fn(s) returns[s] == 1) {
                returns[b] = 1;
                changed = true;
            }
        }
    }
    let mut n = 0;
    for b in 0..exit {
        if entered[b] == 0 || returns[b] == 0 { continue; }
        for l in body.lines[flow.starts[b]..flow.starts[b + 1]] {
            // A table's entries are words of the copy too.
            if l.op == ops::JTAB { n += 1 + l.v[3]; } else if l.is_op() && l.op != ops::MV { n += 1; }
        }
    }
    n
}
