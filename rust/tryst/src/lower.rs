//! Lowering a checked function to detrytus assembly over virtual
//! registers (docs/tryst.md, docs/abi.md), which detrytus-tc's back end
//! (`detrytus_tc::alloc`) gives registers and a frame. This file holds a
//! function's entry, its statements and its control flow; `expr` the
//! operators and conversions, `call` calls, builtins and panics,
//! `place` where values live and how memory is reached, `aggregate`
//! structs, enums and arrays in memory, `matching` the `match`
//! expression, `mono` the instances of generic code.
//!
//! Values are evaluated in the order `crate::flow` lowers them (R37 M6):
//! operands and arguments left to right, the right side of an assignment
//! before its target, an index before the write. Statements, `if` links
//! and arms are iterated; only expression depth recurses, which the
//! parser caps and `compile` gives a big stack (R30, R36, detrytus #164).
//!
//! An aggregate (a struct, an enum, an array) lives in memory. Where an
//! expression gives one as a value, the value is the address of memory
//! of its own, a temporary in the frame that nothing else reaches: so a
//! later write to a place never changes a value already taken from it.
//! Where the memory to fill is known (a `let`, a field, a result), the
//! aggregate is built there directly (`aggregate`).

mod aggregate;
mod atomic;
mod call;
mod compare;
mod dword;
mod expr;
mod matching;
pub(crate) mod mono;
mod place;
mod primitive;

pub(crate) use aggregate::{struct_fields, variant_fields};
pub(crate) use dword::{DIV, helper};
pub(crate) use expr::split_dword;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use detrytus_tc::alloc;

use crate::Error;
use crate::check::{Sig, Typed};
use crate::emit::Data;
use crate::resolve::{Def, LocalId};
use crate::syntax::*;
use crate::types::Ty;
use crate::walk::walk_body;

/// A register: virtual (`%...`), or a fixed one (`a0`, `s0`, `zero`).
pub(crate) type Reg = &'static str;
type R<T> = Result<T, Error>;

const ARGS: [Reg; 6] = ["a0", "a1", "a2", "a3", "a4", "a5"];

/// Where a value lives.
#[derive(Debug, Clone)]
pub(crate) enum Loc {
    /// In registers: one for a scalar, two for a `DWord` (low word
    /// first, R19) or a slice (address, then length, R12).
    Regs(Vec<Reg>),
    /// In memory at a base register plus an offset: a frame slot (from
    /// `s0`), or a place whose address a register holds.
    Mem(Reg, i128),
}

/// The registers a value of `ty` takes, or `None` for an aggregate,
/// which lives in memory and is handled by its address.
pub(crate) fn width(ty: &Ty) -> Option<usize> {
    match ty {
        Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::Float | Ty::Ptr(..) => Some(1),
        Ty::DWord | Ty::Slice(_) => Some(2),
        Ty::Unit | Ty::Never => Some(0),
        Ty::Array(..) | Ty::Adt(..) | Ty::Tuple(_) => None,
        Ty::Param(..) | Ty::Assoc(..) | Ty::Var(_) => {
            unreachable!("generic code is refused before lowering")
        }
        Ty::Closure(_) | Ty::FnItem(..) => unreachable!("closures are refused before lowering"),
    }
}

/// The registers a value of `ty` is handled in: an aggregate's one,
/// its address.
pub(crate) fn words(ty: &Ty) -> usize {
    width(ty).unwrap_or(1)
}

/// Whether an argument for a parameter of mode `mode` and type `ty`
/// travels as the address of its place (docs/tryst.md 7, R17): an
/// `inout` one, and an aggregate. A slice always travels as itself, its
/// address and length, `inout` or not: it is never assigned as a whole,
/// so its elements are all a callee can change.
pub(crate) fn by_address(mode: Mode, ty: &Ty) -> bool {
    match ty {
        Ty::Slice(_) => false,
        _ if mode == Mode::Inout => true,
        _ => width(ty).is_none(),
    }
}

/// Where each word of an argument goes (abi.md 2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgSlot {
    Reg(usize),
    /// The `n`th word on the stack: `3n(sp)` at the call.
    Stack(usize),
}

/// The places of arguments of `widths` words each: `a0` to `a5`, then
/// the stack. A two-word argument never splits between `a5` and the
/// stack: with only `a5` left it goes wholly on the stack, and `a5`
/// stays unused (R21).
pub(crate) fn arg_slots(widths: &[usize]) -> Vec<Vec<ArgSlot>> {
    let mut k = 0;
    let mut out = Vec::with_capacity(widths.len());
    for &n in widths {
        if n == 2 && k == ARGS.len() - 1 {
            k = ARGS.len();
        }
        out.push(
            (0..n)
                .map(|_| {
                    let s = if k < ARGS.len() {
                        ArgSlot::Reg(k)
                    } else {
                        ArgSlot::Stack(k - ARGS.len())
                    };
                    k += 1;
                    s
                })
                .collect(),
        );
    }
    out
}

/// What one function's lowering needs from the module, and what it
/// leaves there.
pub(crate) struct Module<'a> {
    pub t: &'a Typed,
    pub data: &'a mut Data,
    /// Virtual registers made so far in the module (`alloc::vreg`).
    pub vregs: &'a mut usize,
    /// The functions so far small enough to copy into their callers, by
    /// symbol, and the copies made, which number their labels.
    pub inlinable: BTreeMap<String, alloc::Inline>,
    pub inlined: usize,
    /// The helper functions the code calls (`dword::DIV`, `dword::REM`).
    pub helpers: BTreeSet<&'static str>,
    /// A test build's: `+ - *` on an integer panic where they would wrap
    /// (docs/tryst.md section 21).
    pub trap_overflow: bool,
}

/// The most instructions, copies aside, of a function copied into its
/// callers: tc's limit, where a call's own cost is about the same.
const INLINE_MAX: usize = 4;

pub(crate) struct Lower<'a, 'm> {
    t: &'a Typed,
    m: &'m mut Module<'a>,
    /// The instance being lowered, whose types every checked type is
    /// read at; none for a helper (`dword::helper`), which is no
    /// function of the program's.
    inst: Option<mono::Instance>,
    file: String,
    /// The function's assembly symbol.
    sym: String,
    body: Vec<String>,
    labels: usize,
    /// Frame words given to locals in memory.
    slots: i128,
    locals: HashMap<LocalId, Loc>,
    /// Locals passed `inout`, which live in the frame to have an address.
    addressed: HashSet<LocalId>,
    /// Each enclosing loop's labels: where `continue` and `break` go.
    loops: Vec<(String, String)>,
    ret: Ty,
    /// `main` giving `()`, which exits with 0.
    unit_main: bool,
    /// Where an aggregate result goes: the address the caller passed as
    /// a hidden first argument (abi.md 2.3).
    ret_slot: Option<Reg>,
    /// The panics the function's checks jump to, by label, with their
    /// messages: each made on first use, and emitted at the end.
    panics: Vec<(String, &'static str)>,
}

/// The instance `inst` as the lines after its comment: its label and its
/// code.
pub(crate) fn function(
    m: &mut Module,
    file: &str,
    inst: &mono::Instance,
    main: bool,
) -> R<Vec<String>> {
    let t = m.t;
    let f = mono::body(t, inst.def).expect("an instance has a body");
    let sig = mono::sig(t, inst);
    let sym = mono::symbol(t, inst);
    let sym = sym.as_str();
    let mut l = Lower {
        t,
        m,
        inst: Some(inst.clone()),
        file: file.to_string(),
        sym: sym.to_string(),
        body: Vec::new(),
        labels: 0,
        slots: 0,
        locals: HashMap::new(),
        addressed: addressed(t, f.block),
        loops: Vec::new(),
        ret: sig.ret.clone(),
        unit_main: main && sig.ret == Ty::Unit,
        ret_slot: None,
        panics: Vec::new(),
    };
    let results = if l.unit_main { 1 } else { words(&sig.ret) };
    let stack_params = l.params(&f, &sig, mono::receiver(t, inst))?;
    let v = match l.ret_slot {
        // Built where the caller wants it.
        Some(slot) => {
            l.stmts(f.block)?;
            if let Some(tail) = &f.block.tail {
                l.init_at(&Loc::Mem(slot, 0), &sig.ret, tail)?;
            }
            Vec::new()
        }
        None => l.block(f.block)?,
    };
    l.set_results(&v);
    if !l.panics.is_empty() {
        l.emit(format!("j     {}$ret", l.sym));
        for (label, message) in std::mem::take(&mut l.panics) {
            l.label(&label);
            l.panic_with(message);
        }
    }
    let ret = format!("        j     {}$ret", l.sym);
    if l.body.last() == Some(&ret) {
        l.body.pop();
    }
    let body = std::mem::take(&mut l.body);
    let (slots, m) = (l.slots, l.m);
    let vregs = &mut *m.vregs;
    let body = alloc::inline(body, &m.inlinable, &mut m.inlined, &mut || {
        *vregs += 1;
        alloc::vreg(*vregs)
    });
    if !main
        && let Some(cost) = alloc::inline_cost(&body, slots, stack_params)
        && cost <= INLINE_MAX
    {
        m.inlinable.insert(sym.to_string(), alloc::Inline { body: body.clone() });
    }
    let done = alloc::finish(alloc::Func { name: sym, results, slots, stack_params, body })
        .map_err(|e| Error::new(file, f.line, e))?;
    let mut out = vec![format!("{sym}:")];
    out.extend(br3_reach(sym, done));
    Ok(out)
}

/// The comment a `Trit` match puts before its `br3`, then `file:line`.
pub(crate) const MATCH_AT: &str = "# match at ";

/// The most words a `br3` reaches either way (isa.md 7.10: eight trits).
const BR3_REACH: i128 = 3280;

/// `code` with each `br3` checked for reach where it is assembled: an
/// `.assert` before it, naming its match's place in the Tryst source, so
/// an arm too far away (R38 (4) defers moving it) fails with that place
/// rather than only a line of the assembly. The targets are read from
/// the finished code, since the back end may have retargeted them.
fn br3_reach(sym: &str, code: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(code.len());
    let mut at = String::new();
    let mut n = 0;
    for line in code {
        if let Some(place) = line.trim_start().strip_prefix(MATCH_AT) {
            // The place goes into an assembler string: escape it.
            at = place.replace('\\', "\\\\").replace('"', "\\\"");
        } else if let Some(args) = line.trim_start().strip_prefix("br3") {
            let targets: Vec<&str> = args.split(',').skip(1).map(str::trim).collect();
            n += 1;
            let here = format!("{sym}$br3${n}");
            for t in targets {
                out.push(format!(
                    "        .assert ({t} - {here} <= {r}) * ({t} - {here} >= -{r}), \"{at}: this match's arm is past br3's reach of {BR3_REACH} words (isa.md 7.10): move a long arm into a function\"",
                    r = 3 * BR3_REACH
                ));
            }
            out.push(format!("{here}:"));
        }
        out.push(line);
    }
    out
}

/// The locals of `body` that need an address: those passed `inout` by
/// name, and those a place given to `builtin::addr` or `addr_mut` starts
/// from (section 22).
fn addressed(t: &Typed, body: &Block) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    let _ = walk_body(body, &mut |e: &Expr| -> Result<(), ()> {
        let (args, taken) = match &e.kind {
            ExprKind::Call { callee, args } => {
                let b = t.program.uses.get(&callee.id);
                (args, matches!(b, Some(Def::Builtin("addr" | "addr_mut"))))
            }
            ExprKind::MethodCall { args, .. } => (args, false),
            _ => return Ok(()),
        };
        for a in args.iter().filter(|a| a.inout || taken) {
            let mut root = &a.expr;
            while let ExprKind::Field { expr, .. }
            | ExprKind::TupleField { expr, .. }
            | ExprKind::Index { expr, .. } = &root.kind
            {
                root = expr;
            }
            if let ExprKind::Path(_) = root.kind
                && let Some(Def::Local(l)) = t.program.uses.get(&root.id)
                && !matches!(t.types[&root.id], Ty::Slice(_))
                && (taken || std::ptr::eq(root, &a.expr))
            {
                out.insert(*l);
            }
        }
        Ok(())
    });
    out
}

impl<'a> Lower<'a, '_> {
    // --- emitting --------------------------------------------------------------

    fn emit(&mut self, s: impl AsRef<str>) {
        self.body.push(format!("        {}", s.as_ref()));
    }

    fn label(&mut self, l: &str) {
        self.body.push(format!("{l}:"));
    }

    fn new_label(&mut self) -> String {
        self.labels += 1;
        format!("{}${}", self.sym, self.labels)
    }

    /// The label a check jumps to to panic with `message`, made on first
    /// use as the function's `$` and `name`; the function ends with the
    /// panic there.
    fn panic_label(&mut self, name: &str, message: &'static str) -> String {
        if let Some((label, _)) = self.panics.iter().find(|(_, m)| *m == message) {
            return label.clone();
        }
        let label = format!("{}${name}", self.sym);
        self.panics.push((label.clone(), message));
        label
    }

    fn vreg(&mut self) -> Reg {
        *self.m.vregs += 1;
        alloc::vreg(*self.m.vregs)
    }

    fn vregs(&mut self, n: usize) -> Vec<Reg> {
        (0..n).map(|_| self.vreg()).collect()
    }

    /// `e`'s type in this instance.
    fn ty(&self, e: &Expr) -> Ty {
        self.mono(&self.t.types[&e.id])
    }

    /// A checked type, written in the parameters of the instance's item,
    /// at the instance's types.
    fn mono(&self, ty: &Ty) -> Ty {
        match &self.inst {
            Some(inst) => mono::concrete(self.t, inst, ty),
            None => ty.clone(),
        }
    }

    /// The type of local `l` in this instance.
    fn local_ty(&self, l: LocalId) -> Ty {
        self.mono(&self.t.locals[l.0 as usize].ty)
    }

    /// Frame room for a value of `ty`: its place, from `s0` (abi.md 2.4:
    /// `ra` at -3, the caller's `s0` at -6, locals below), centred on a
    /// word when it is word-aligned and starting at the slot's lowest
    /// tryte otherwise (abi.md 1.2).
    ///
    /// A slot is never given to anything else for the rest of the
    /// function. That keeps ruling V: a temporary lives until the
    /// outermost call of its statement returns, so a view of one passed
    /// straight to a call (`two(mk(1).words(), mk(50).words())`) reads
    /// it intact. Reusing slots must keep that span.
    fn allocate(&mut self, ty: &Ty) -> Loc {
        let layout = self.t.layout(ty);
        self.slots += (i128::from(layout.size) + 2) / 3;
        let centre = -3 * (2 + self.slots);
        Loc::Mem("s0", if layout.word_aligned { centre } else { centre - 1 })
    }

    /// Copies `v` into `out`, unless `v` never finished (`Never`).
    fn copy_into(&mut self, out: &[Reg], v: &[Reg]) {
        // Only what never finishes gives a value of another width (none).
        debug_assert!(v.len() == out.len() || v.is_empty(), "{} words into {}", v.len(), out.len());
        if v.len() == out.len() {
            for (o, x) in out.iter().zip(v) {
                self.emit(format!("mv    {o}, {x}"));
            }
        }
    }

    // --- the function ----------------------------------------------------------

    /// Binds the receiver and parameters from where the caller put them,
    /// after the hidden address of an aggregate result; whether any came
    /// on the stack.
    fn params(&mut self, f: &mono::Body, sig: &Sig, recv: Option<Ty>) -> R<bool> {
        let hidden = usize::from(width(&sig.ret).is_none());
        let mut params: Vec<(ExprId, Mode, Ty, usize)> = Vec::new();
        if let (Some(r), Some(ty)) = (f.receiver, recv) {
            params.push((r.id, r.mode, ty, r.line));
        }
        for (p, pt) in f.params.iter().zip(&sig.params) {
            params.push((p.id, p.mode, pt.ty.clone(), p.line));
        }
        let widths: Vec<usize> = std::iter::repeat_n(1, hidden)
            .chain(params.iter().map(|(_, mode, ty, _)| {
                if by_address(*mode, ty) { 1 } else { width(ty).expect("by value: a scalar") }
            }))
            .collect();
        let mut slots = arg_slots(&widths);
        if hidden == 1 {
            let slot = self.vreg();
            self.emit(format!("mv    {slot}, a0"));
            self.ret_slot = Some(slot);
            slots.remove(0);
        }
        let mut stack = false;
        for ((id, mode, ty, _), places) in params.into_iter().zip(slots) {
            let regs = self.vregs(places.len());
            for (r, s) in regs.iter().zip(&places) {
                match s {
                    ArgSlot::Reg(i) => self.emit(format!("mv    {r}, {}", ARGS[*i])),
                    ArgSlot::Stack(j) => {
                        // The caller's words at 0(sp), 3(sp), ... on entry,
                        // where s0 points (abi.md 2.2).
                        stack = true;
                        self.emit(format!("lw    {r}, {}(s0)", 3 * j));
                    }
                }
            }
            let local = self.t.program.bindings[&id];
            let loc = if by_address(mode, &ty) {
                Loc::Mem(regs[0], 0)
            } else if self.addressed.contains(&local) {
                let loc = self.allocate(&ty);
                self.write(&loc, &ty, &regs);
                loc
            } else {
                Loc::Regs(regs)
            };
            self.locals.insert(local, loc);
        }
        Ok(stack)
    }

    /// Leaves a function's result in `a0` (and `a1`); `main` giving `()`
    /// exits with 0. An aggregate is already in the caller's memory,
    /// whose address goes back in `a0` (abi.md 2.3).
    fn set_results(&mut self, v: &[Reg]) {
        if self.unit_main {
            self.emit("li    a0, 0");
            return;
        }
        if let Some(slot) = self.ret_slot {
            self.emit(format!("mv    a0, {slot}"));
            return;
        }
        if width(&self.ret) == Some(v.len()) {
            for (i, r) in v.iter().enumerate() {
                self.emit(format!("mv    {}, {r}", ARGS[i]));
            }
        }
    }

    // --- blocks and statements -------------------------------------------------

    /// A block's value: its tail's, or nothing.
    fn block(&mut self, b: &Block) -> R<Vec<Reg>> {
        self.stmts(b)?;
        match &b.tail {
            Some(e) => self.value(e),
            None => Ok(Vec::new()),
        }
    }

    /// A block's statements, its tail left out.
    fn stmts(&mut self, b: &Block) -> R<()> {
        for s in &b.stmts {
            match s {
                Stmt::Let { id, init, .. } => self.let_stmt(*id, init.as_ref())?,
                Stmt::LetPat { pat, init, .. } => self.let_pattern(pat, init)?,
                Stmt::Expr { expr, .. } => {
                    self.value(expr)?;
                }
            }
        }
        Ok(())
    }

    fn let_stmt(&mut self, id: ExprId, init: Option<&Expr>) -> R<()> {
        let local = self.t.program.bindings[&id];
        let ty = self.local_ty(local);
        let loc = match width(&ty) {
            None => {
                let loc = self.allocate(&ty);
                if let Some(e) = init {
                    self.init_at(&loc, &ty, e)?;
                }
                loc
            }
            Some(n) => {
                let v = init.map(|e| self.value_as(e, &ty)).transpose()?;
                let loc = if self.addressed.contains(&local) {
                    self.allocate(&ty)
                } else {
                    Loc::Regs(self.vregs(n))
                };
                if let Some(v) = v {
                    self.write(&loc, &ty, &v);
                }
                loc
            }
        };
        self.locals.insert(local, loc);
        Ok(())
    }

    // --- control flow ----------------------------------------------------------

    fn if_chain(&mut self, e: &Expr, links: &[IfLink], otherwise: Option<&Block>) -> R<Vec<Reg>> {
        let out = self.vregs(words(&self.ty(e)));
        let end = self.new_label();
        for link in links {
            let next = self.new_label();
            self.branch(&link.cond, &next, false)?;
            let v = self.block(&link.then)?;
            self.copy_into(&out, &v);
            self.emit(format!("j     {end}"));
            self.label(&next);
        }
        if let Some(b) = otherwise {
            let v = self.block(b)?;
            self.copy_into(&out, &v);
        }
        self.label(&end);
        Ok(out)
    }

    /// `while` (with `cond`) or `loop`.
    fn loop_body(&mut self, cond: Option<&Expr>, body: &Block) -> R<()> {
        let head = self.new_label();
        let exit = self.new_label();
        self.label(&head);
        if let Some(c) = cond {
            self.branch(c, &exit, false)?;
        }
        self.loops.push((head.clone(), exit.clone()));
        self.block(body)?;
        self.loops.pop();
        self.emit(format!("j     {head}"));
        self.label(&exit);
        Ok(())
    }

    /// `for var in lo..hi`: `hi` is evaluated once, before the first
    /// round, and the variable counts up to `hi - 1`.
    fn for_loop(&mut self, var: ExprId, iter: &Expr, body: &Block) -> R<()> {
        let ExprKind::Range { lo: Some(lo), hi: Some(hi) } = &iter.kind else {
            unreachable!("the checker allows only `a..b` in a `for`")
        };
        let lo = self.value_as(lo, &Ty::Word)?[0];
        let hi = self.value_as(hi, &Ty::Word)?[0];
        let i = self.vreg();
        self.emit(format!("mv    {i}, {lo}"));
        let (head, step, exit) = (self.new_label(), self.new_label(), self.new_label());
        self.label(&head);
        self.emit(format!("bge   {i}, {hi}, {exit}"));
        // The variable is immutable, so it can be the counter itself,
        // unless its address is taken: then each round copies it home.
        let local = self.t.program.bindings[&var];
        let home = if self.addressed.contains(&local) {
            let home = self.allocate(&Ty::Word);
            self.write(&home, &Ty::Word, &[i]);
            home
        } else {
            Loc::Regs(vec![i])
        };
        self.locals.insert(local, home);
        self.loops.push((step.clone(), exit.clone()));
        self.block(body)?;
        self.loops.pop();
        self.label(&step);
        self.emit(format!("addi  {i}, {i}, 1"));
        self.emit(format!("j     {head}"));
        self.label(&exit);
        Ok(())
    }

    fn return_expr(&mut self, v: Option<&Expr>) -> R<()> {
        let ret = self.ret.clone();
        let vals = match (v, self.ret_slot) {
            (Some(x), Some(slot)) => {
                self.init_at(&Loc::Mem(slot, 0), &ret, x)?;
                Vec::new()
            }
            (Some(x), None) => self.value_as(x, &ret)?,
            (None, _) => Vec::new(),
        };
        self.set_results(&vals);
        self.emit(format!("j     {}$ret", self.sym));
        Ok(())
    }

    fn break_or_continue(&mut self, brk: bool) {
        let (cont, exit) = self.loops.last().cloned().expect("the checker keeps these in loops");
        self.emit(format!("j     {}", if brk { exit } else { cont }));
    }
}

#[cfg(test)]
mod tests {
    use super::ArgSlot::{Reg, Stack};
    use super::*;

    #[test]
    fn a_two_word_argument_never_splits_at_a5() {
        // Five words, then a DWord: it goes wholly on the stack, a5 stays
        // unused, and what follows goes on the stack too (R21).
        let slots = arg_slots(&[1, 1, 1, 1, 1, 2, 1]);
        assert_eq!(slots[4], vec![Reg(4)]);
        assert_eq!(slots[5], vec![Stack(0), Stack(1)]);
        assert_eq!(slots[6], vec![Stack(2)]);
        // With room, a slice takes two registers in order.
        assert_eq!(arg_slots(&[2, 2]), vec![vec![Reg(0), Reg(1)], vec![Reg(2), Reg(3)]]);
        assert_eq!(arg_slots(&[1, 1, 1, 1, 2])[4], vec![Reg(4), Reg(5)]);
    }
}
