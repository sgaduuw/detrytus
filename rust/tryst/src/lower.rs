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
mod closure;
mod compare;
pub(crate) mod drop;
mod dword;
mod expr;
mod format;
mod matching;
mod memory;
pub(crate) mod mono;
mod place;
mod primitive;

pub(crate) use aggregate::{struct_fields, variant_fields};
pub(crate) use dword::{DIV, helper};
pub(crate) use expr::split_dword;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use detrytus_tc::alloc;

use crate::Error;
use crate::check::{Hold, LocalKind, Sig, Typed};
use crate::emit::Data;
use crate::flow::When;
use crate::resolve::{Def, ItemId, LocalId};
use crate::syntax::*;
use crate::types::{CaptureMode, Ty};
use crate::walk::{walk_body, walk_expr};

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
pub(crate) fn width(t: &Typed, ty: &Ty) -> Option<usize> {
    match ty {
        Ty::Adt(..) if t.is_one_word(ty) => Some(1),
        Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::Float | Ty::Ptr(..) => Some(1),
        Ty::DWord | Ty::Slice(_) => Some(2),
        // A function passed as a closure keeps nothing (abi.md 2.6).
        Ty::Unit | Ty::Never | Ty::FnItem(..) => Some(0),
        Ty::Array(..) | Ty::Adt(..) | Ty::Tuple(_) | Ty::Closure(..) => None,
        Ty::Param(..) | Ty::Assoc(..) | Ty::Var(_) => {
            unreachable!("generic code is refused before lowering")
        }
    }
}

/// The registers a value of `ty` is handled in: an aggregate's one,
/// its address.
pub(crate) fn words(t: &Typed, ty: &Ty) -> usize {
    width(t, ty).unwrap_or(1)
}

/// Whether an argument for a parameter of mode `mode` and type `ty`
/// travels as the address of its place (docs/tryst.md 7, R17): an
/// `inout` one, and an aggregate. A slice always travels as itself, its
/// address and length, `inout` or not: it is never assigned as a whole,
/// so its elements are all a callee can change.
pub(crate) fn by_address(t: &Typed, mode: Mode, ty: &Ty) -> bool {
    match ty {
        Ty::Slice(_) => false,
        _ if mode == Mode::Inout => true,
        _ => width(t, ty).is_none(),
    }
}

/// Whether an operand of type `ty` that is a place is kept as an address
/// or a view while later operands run (docs/tryst.md section 7), rather
/// than read into registers at once. A type parameter may be either, so
/// generic code is held to the first.
pub(crate) fn kept(t: &Typed, ty: &Ty) -> bool {
    matches!(ty, Ty::Slice(_) | Ty::Param(..) | Ty::Assoc(..)) || by_address(t, Mode::Let, ty)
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
    /// How many calls of each function the code makes, by symbol, a
    /// root's counted as more than one (`emit::call_sites`).
    pub sites: HashMap<String, usize>,
    /// The helper functions the code calls (`dword::DIV`, `dword::REM`).
    pub helpers: BTreeSet<&'static str>,
    /// The statics whose address emitted code takes (`place`), inlined
    /// copies included. A crate's or the prelude's is data only if it is
    /// here, as its functions are code only where called.
    pub reached: BTreeSet<ItemId>,
    /// A test build's: `+ - *` on an integer panic where they would wrap
    /// (docs/tryst.md section 21).
    pub trap_overflow: bool,
}

/// The most instructions, copies aside, on the paths that return of a
/// function copied into every caller (`alloc::inline_candidate`); one
/// with a single call is copied whatever its size, as tc does, and left
/// out once copied (`emit`). Chosen by measuring trylobite's file server
/// (CONTEXT.md), counted after the back end folds constants: below it
/// the chains of small reads stay calls, above it code grows and steps
/// do not fall.
const INLINE_MAX: usize = 40;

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
    /// The names of the arm whose guard is being lowered that take an
    /// aggregate over, each with its local in the guard (matching.rs).
    looked_at: Vec<(LocalId, LocalId)>,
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
    drops: drop::State<'a>,
}

/// The instance `inst` as the lines after its comment: its label and its
/// code.
pub(crate) fn function(
    m: &mut Module,
    file: &str,
    inst: &mono::Instance,
    main: bool,
) -> R<Vec<String>> {
    if inst.closure.is_some() {
        return closure_code(m, file, inst);
    }
    if inst.drops {
        return drop::function(m, file, inst);
    }
    let t = m.t;
    let f = mono::body(t, inst.def).expect("an instance has a body");
    let sig = mono::sig(t, inst);
    let mut l = Lower::new(m, file, inst, addressed(t, Code::Body(f.block)), &sig);
    l.unit_main = main && sig.ret == Ty::Unit;
    let mut params: Vec<(ExprId, Mode, Ty)> = Vec::new();
    if let (Some(r), Some(ty)) = (f.receiver, mono::receiver(t, inst)) {
        params.push((r.id, r.mode, ty));
    }
    params.extend(f.params.iter().zip(&sig.params).map(|(p, pt)| (p.id, p.mode, pt.ty.clone())));
    let (stack_params, _) = l.params(params, false);
    l.drops(f.block.id, When::Enter);
    let v = match l.ret_slot {
        // Built where the caller wants it.
        Some(slot) => {
            l.stmts(f.block)?;
            if let Some(tail) = &f.block.tail {
                l.drops(tail.id, When::Open);
                l.result_at(slot, tail)?;
            }
            l.end_block(f.block);
            Vec::new()
        }
        None => l.block(f.block)?,
    };
    l.drops(f.block.id, When::Leave);
    l.finish(v, stack_params, main, f.line)
}

/// The code of a closure (abi.md 2.6): a function whose first argument,
/// after an aggregate result's address, is the address of the closure's
/// value, which holds what it captured; then the closure's parameters.
/// Its body reads each capture where the value holds it, or through the
/// address it holds.
fn closure_code(m: &mut Module, file: &str, inst: &mono::Instance) -> R<Vec<String>> {
    let t = m.t;
    let c = inst.closure.expect("a closure's code");
    let (cparams, body) = mono::closure_body(t, c);
    let sig = mono::sig(t, inst);
    let mut l = Lower::new(m, file, inst, addressed(t, Code::Closure(body)), &sig);
    let params = cparams.iter().zip(&sig.params).map(|(p, pt)| (p.id, pt.mode, pt.ty.clone()));
    let (stack_params, env) = l.params(params.collect(), true);
    let env = env.expect("a closure's code takes its value");
    // Its type here: as its body has it, at the instance's types.
    let info = &t.adts.closures[c.0 as usize];
    let Ty::Closure(_, args) = l.mono(&t.types[&info.expr]) else {
        unreachable!("a closure's type")
    };
    let (offsets, _) = t.closure_layout(c, &args);
    let fields = t.closure_fields(c, &args);
    for ((k, off), field) in info.captures.iter().zip(offsets).zip(fields) {
        let loc = if closure::held_by_address(k, &field) {
            let p = l.vreg();
            l.emit(format!("lw    {p}, {off}({env})"));
            Loc::Mem(p, 0)
        } else {
            Loc::Mem(env, i128::from(off))
        };
        l.locals.insert(k.place, loc);
    }
    l.drops(body.id, When::Enter);
    l.drops(body.id, When::Open);
    let v = match l.ret_slot {
        Some(slot) => {
            l.result_at(slot, body)?;
            Vec::new()
        }
        None => l.value_as(body, &sig.ret)?,
    };
    l.drops(body.id, When::Temps);
    l.drops(body.id, When::Leave);
    l.finish(v, stack_params, false, info.line)
}

impl<'a, 'm> Lower<'a, 'm> {
    fn new(
        m: &'m mut Module<'a>,
        file: &str,
        inst: &mono::Instance,
        addressed: HashSet<LocalId>,
        sig: &Sig,
    ) -> Lower<'a, 'm> {
        let t = m.t;
        Lower {
            t,
            m,
            inst: Some(inst.clone()),
            file: file.to_string(),
            sym: mono::symbol(t, inst),
            body: Vec::new(),
            labels: 0,
            slots: 0,
            locals: HashMap::new(),
            looked_at: Vec::new(),
            addressed,
            loops: Vec::new(),
            ret: sig.ret.clone(),
            unit_main: false,
            ret_slot: None,
            panics: Vec::new(),
            drops: drop::State::new(t, inst),
        }
    }

    /// The code's end, once its value `v` is made: the results, the
    /// panics its checks jump to, a copy of it kept to put into its
    /// callers if it is small, and its registers and frame.
    fn finish(
        mut self,
        v: Vec<Reg>,
        stack_params: bool,
        main: bool,
        line: usize,
    ) -> R<Vec<String>> {
        let results = if self.unit_main { 1 } else { words(self.t, &self.ret) };
        self.set_results(&v);
        if !self.panics.is_empty() {
            self.emit(format!("j     {}$ret", self.sym));
            for (label, message) in std::mem::take(&mut self.panics) {
                self.label(&label);
                self.panic_with(message);
            }
        }
        let ret = format!("        j     {}$ret", self.sym);
        if self.body.last() == Some(&ret) {
            self.body.pop();
        }
        let Lower { body, slots, m, sym, file, .. } = self;
        let before = alloc::watch::on().then(|| (body.clone(), m.inlined));
        let vregs = &mut *m.vregs;
        let body = alloc::inline(body, &m.inlinable, &mut m.inlined, &mut || {
            *vregs += 1;
            alloc::vreg(*vregs)
        });
        let copy = match main {
            true => None,
            false => alloc::inline_candidate(&sym, &body, results, slots, stack_params),
        };
        let cost = copy.as_ref().map(|c| c.1);
        if let Some((copy, cost)) = copy
            && (cost <= INLINE_MAX || m.sites.get(&sym) == Some(&1))
        {
            m.inlinable.insert(sym.clone(), alloc::Inline { body: copy });
        }
        let done = alloc::finish(alloc::Func { name: &sym, results, slots, stack_params, body });
        if let Some((body, copies)) = before {
            let calls = (!main).then(|| m.sites.get(&sym).copied().unwrap_or(0));
            alloc::watch::came_from(alloc::watch::Before { body, copies, calls, cost });
        }
        let done = done.map_err(|e| Error::new(&file, line, e))?;
        let mut out = vec![format!("{sym}:")];
        out.extend(br3_reach(&sym, done));
        Ok(out)
    }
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

/// Code to lower: a function's body, or a closure's.
enum Code<'a> {
    Body(&'a Block),
    Closure(&'a Expr),
}

/// The local that place `e` is, or is a part of, unless it is a slice,
/// whose elements are elsewhere.
fn local_at_root(t: &Typed, mut e: &Expr) -> Option<LocalId> {
    while let ExprKind::Field { expr, .. }
    | ExprKind::TupleField { expr, .. }
    | ExprKind::Index { expr, .. } = &e.kind
    {
        e = expr;
    }
    match t.program.uses.get(&e.id) {
        Some(Def::Local(l)) if !matches!(t.types[&e.id], Ty::Slice(_)) => Some(*l),
        _ => None,
    }
}

/// The locals of `code` that need an address: those passed `inout`, whole
/// or in part, as an argument or a receiver, those a place given to
/// `builtin::addr` or `addr_mut` starts from (section 22), and those a
/// closure borrows other than a slice, which it holds by address (abi.md
/// 2.6). A part counts too: a struct held in a register has one.
///
/// A name in a guard is where the arm's is, so an address of one is an
/// address of the other.
fn addressed(t: &Typed, code: Code) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    let mut guards = Vec::new();
    let mut f = |e: &Expr| -> Result<(), ()> {
        if let ExprKind::Match { arms, .. } = &e.kind {
            guards.extend(arms.iter().filter_map(|a| t.program.guard_names.get(&a.pat.id)));
        }
        if let ExprKind::Closure { .. } = e.kind {
            let Ty::Closure(c, _) = &t.types[&e.id] else { unreachable!("a closure's type") };
            let borrowed = t.adts.closures[c.0 as usize].captures.iter().filter(|k| {
                matches!(k.mode, CaptureMode::Let | CaptureMode::Inout)
                    && !matches!(k.ty, Ty::Slice(_))
            });
            out.extend(borrowed.map(|k| k.place));
            return Ok(());
        }
        if let ExprKind::MethodCall { recv, .. } = &e.kind
            && let Some(l) = local_at_root(t, recv)
            && let Some(sig) = t.methods.get(&e.id).and_then(|d| t.sigs.get(d))
            && sig.receiver.is_some_and(|(m, _)| m == Mode::Inout)
        {
            out.insert(l);
        }
        let (args, taken) = match &e.kind {
            ExprKind::Call { callee, args } => {
                let b = t.program.uses.get(&callee.id);
                (args, matches!(b, Some(Def::Builtin("addr" | "addr_mut"))))
            }
            ExprKind::MethodCall { args, .. } => (args, false),
            _ => return Ok(()),
        };
        let given = args.iter().filter(|a| a.inout || taken);
        out.extend(given.filter_map(|a| local_at_root(t, &a.expr)));
        Ok(())
    };
    let _ = match code {
        Code::Body(b) => walk_body(b, &mut f),
        Code::Closure(e) => walk_expr(e, &mut f),
    };
    for &(l, own) in guards.into_iter().flatten() {
        if out.contains(&own) {
            out.insert(l);
        }
    }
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
    /// use; the function ends with the panic there.
    fn panic_label(&mut self, message: &'static str) -> String {
        if let Some((label, _)) = self.panics.iter().find(|(_, m)| *m == message) {
            return label.clone();
        }
        let label = self.new_label();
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
    ///
    /// A value of no size gets no slot and the address 0, which nothing
    /// is read or written through (abi.md 1.1: an empty slice may have
    /// any address). An address from `s0` would assume a frame pointer
    /// that a function with no other slot never sets up.
    fn allocate(&mut self, ty: &Ty) -> Loc {
        let layout = self.t.layout(ty);
        if layout.size == 0 {
            return Loc::Mem("zero", 0);
        }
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

    /// Binds the parameters (the receiver first, for a method) from where
    /// the caller put them, after the hidden address of an aggregate
    /// result and, for a closure's code (`env`), the address of the
    /// closure's value, which it gives; and whether any came on the stack.
    fn params(&mut self, params: Vec<(ExprId, Mode, Ty)>, env: bool) -> (bool, Option<Reg>) {
        let hidden = usize::from(width(self.t, &self.ret).is_none());
        let widths: Vec<usize> = std::iter::repeat_n(1, hidden + usize::from(env))
            .chain(params.iter().map(|(_, mode, ty)| {
                if by_address(self.t, *mode, ty) {
                    1
                } else {
                    width(self.t, ty).expect("by value: a scalar")
                }
            }))
            .collect();
        let mut slots = arg_slots(&widths).into_iter();
        if hidden == 1 {
            let slot = self.vreg();
            self.emit(format!("mv    {slot}, a0"));
            self.ret_slot = Some(slot);
            slots.next();
        }
        // The first or second word: always a register.
        let env = env.then(|| {
            slots.next();
            let r = self.vreg();
            self.emit(format!("mv    {r}, {}", ARGS[hidden]));
            r
        });
        let mut stack = false;
        for ((id, mode, ty), places) in params.into_iter().zip(slots) {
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
            let loc = if by_address(self.t, mode, &ty) {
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
        (stack, env)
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
        if width(self.t, &self.ret) == Some(v.len()) {
            for (i, r) in v.iter().enumerate() {
                self.emit(format!("mv    {}, {r}", ARGS[i]));
            }
        }
    }

    // --- blocks and statements -------------------------------------------------

    /// A block's value: its tail's, or nothing.
    fn block(&mut self, b: &Block) -> R<Vec<Reg>> {
        self.stmts(b)?;
        let v = match &b.tail {
            Some(e) => {
                self.drops(e.id, When::Open);
                self.value(e)?
            }
            None => Vec::new(),
        };
        self.end_block(b);
        Ok(v)
    }

    /// Drops what goes when a block's value is made.
    fn end_block(&mut self, b: &Block) {
        if let Some(e) = &b.tail {
            self.drops(e.id, When::Temps);
        }
        self.drops(b.id, When::Scope);
    }

    /// A block's statements, its tail left out.
    fn stmts(&mut self, b: &Block) -> R<()> {
        for s in &b.stmts {
            let e = match s {
                Stmt::Let { init, .. } => init.as_ref(),
                Stmt::LetPat { init, .. } => Some(init),
                Stmt::Expr { expr, .. } => Some(expr),
            };
            if let Some(e) = e {
                self.drops(e.id, When::Open);
            }
            match s {
                Stmt::Let { id, init, .. } => {
                    self.let_stmt(*id, init.as_ref())?;
                    self.drops(*id, When::Bound);
                    // `let _`, whose value goes at once.
                    self.drops(*id, When::Scope);
                }
                Stmt::LetPat { pat, init, otherwise, .. } => {
                    self.let_pattern(pat, init, otherwise.as_deref())?;
                    self.drops(pat.id, When::Bound);
                }
                Stmt::Expr { expr, .. } => {
                    self.value(expr)?;
                }
            }
            if let Some(e) = e {
                self.drops(e.id, When::Temps);
            }
        }
        Ok(())
    }

    fn let_stmt(&mut self, id: ExprId, init: Option<&Expr>) -> R<()> {
        let local = self.t.program.bindings[&id];
        let ty = self.local_ty(local);
        let loc = match width(self.t, &ty) {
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
        let out = self.vregs(words(self.t, &self.ty(e)));
        let end = self.new_label();
        for link in links {
            let next = self.new_label();
            self.condition(&link.cond, &next)?;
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
            self.condition(c, &exit)?;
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
    fn for_loop(&mut self, e: &Expr, var: ExprId, iter: &Expr, body: &Block) -> R<()> {
        if self.t.calls.contains_key(&e.id) {
            return self.for_iterator(e, var, iter, body);
        }
        // A range `a..b` has no type of its own: only its ends do.
        if self.t.types.contains_key(&iter.id)
            && let Ty::Slice(elem) = self.ty(iter)
        {
            return self.for_slice(var, iter, &elem, body);
        }
        let ExprKind::Range { lo: Some(lo), hi: Some(hi) } = &iter.kind else {
            unreachable!("the checker allows only `a..b` and slices in a `for`")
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

    /// `for x in v` over a slice (section 25): no iterator is made; the
    /// loop counts the elements and keeps a pointer to the one it is at.
    /// The variable is that element where it lies, except a `Copy`
    /// scalar seen through a `let` borrow, which is read into registers
    /// each round: the slice is borrowed for the loop, so nothing changes
    /// it while the copy is used.
    fn for_slice(&mut self, var: ExprId, iter: &Expr, elem: &Ty, body: &Block) -> R<()> {
        let s = self.value(iter)?;
        let (at, len) = (self.vreg(), s[1]);
        self.emit(format!("mv    {at}, {}", s[0]));
        let i = self.int(0);
        let size = i128::from(self.t.layout(elem).size);
        let local = self.t.program.bindings[&var];
        let exclusive = self.t.locals[local.0 as usize].kind == LocalKind::For(Hold::Exclusive);
        let copied = match width(self.t, elem) {
            Some(n) if !exclusive && !self.addressed.contains(&local) => Some(self.vregs(n)),
            _ => None,
        };
        let home = match &copied {
            Some(rs) => Loc::Regs(rs.clone()),
            None => Loc::Mem(at, 0),
        };
        self.locals.insert(local, home.clone());
        let (head, step, exit) = (self.new_label(), self.new_label(), self.new_label());
        self.label(&head);
        self.emit(format!("bge   {i}, {len}, {exit}"));
        if copied.is_some() {
            let v = self.read(&Loc::Mem(at, 0), elem);
            self.write(&home, elem, &v);
        }
        self.loops.push((step.clone(), exit.clone()));
        self.block(body)?;
        self.loops.pop();
        self.label(&step);
        self.emit(format!("addi  {i}, {i}, 1"));
        self.emit(format!("addi  {at}, {at}, {size}"));
        self.emit(format!("j     {head}"));
        self.label(&exit);
        Ok(())
    }

    /// `for x in it` over an iterator (section 25): the iterator is moved
    /// into a temporary, and each round calls its `next`, the call the
    /// checker recorded under the loop, into a slot of its own; `Some`'s
    /// payload moves into the variable.
    fn for_iterator(&mut self, e: &Expr, var: ExprId, iter: &Expr, body: &Block) -> R<()> {
        let ty = self.ty(iter);
        let it = self.allocate(&ty);
        self.init_at(&it, &ty, iter)?;
        let (sym, sig) = self.callee(e)?;
        let opt = sig.ret;
        let Ty::Adt(_, args) = &opt else { unreachable!("`next` gives an `Option`") };
        let item = args[0].clone();
        let slot = self.allocate(&opt);
        let some = self.variant_index(&opt, "Some");
        let at = i128::from(self.variant_fields(&opt, some).1[0]);
        let local = self.t.program.bindings[&var];
        let home = match width(self.t, &item) {
            Some(n) if !self.addressed.contains(&local) => Loc::Regs(self.vregs(n)),
            _ => self.allocate(&item),
        };
        self.locals.insert(local, home.clone());
        let (head, exit) = (self.new_label(), self.new_label());
        self.label(&head);
        let (dest, recv) = (self.address_of(&slot), self.address_of(&it));
        self.finish_call(&sym, &opt, &[vec![dest], vec![recv]], Some(dest));
        let Loc::Mem(b, o) = slot else { unreachable!("an `Option` lives in memory") };
        let tag = self.tag(b, o, &opt);
        let k = self.int(some as i128);
        self.emit(format!("bne   {tag}, {k}, {exit}"));
        let payload = Loc::Mem(b, o + at);
        match &home {
            Loc::Regs(_) => {
                let v = self.read(&payload, &item);
                self.write(&home, &item, &v);
            }
            Loc::Mem(..) => self.copy(&home, &payload, &item),
        }
        self.drops(var, When::Bound);
        self.loops.push((head.clone(), exit.clone()));
        self.block(body)?;
        self.drops(var, When::Scope);
        self.loops.pop();
        self.emit(format!("j     {head}"));
        self.label(&exit);
        Ok(())
    }

    fn return_expr(&mut self, e: &Expr, v: Option<&Expr>) -> R<()> {
        let ret = self.ret.clone();
        let vals = match (v, self.ret_slot) {
            (Some(x), Some(slot)) => {
                self.result_at(slot, x)?;
                Vec::new()
            }
            (Some(x), None) => self.value_as(x, &ret)?,
            (None, _) => Vec::new(),
        };
        self.drops(e.id, When::Exit);
        self.set_results(&vals);
        self.emit(format!("j     {}$ret", self.sym));
        Ok(())
    }

    fn break_or_continue(&mut self, e: &Expr, brk: bool) {
        self.drops(e.id, When::Exit);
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
