//! Calls (docs/tryst.md sections 6, 7, 9 and 14, abi.md 2): functions,
//! methods and trait methods at their instances, `extern fn`s, builtins,
//! and panics. Arguments are evaluated left to right (R37 M6) into
//! registers of their own, then moved to `a0`..`a5` and the stack just
//! before the call.

use super::{ARGS, ArgSlot, Loc, Lower, R, Reg, arg_slots, by_address, mono, width, words};
use crate::check::atomic::signature;
use crate::check::format::form;
use crate::check::memory::parameters;
use crate::check::{Callee, Sig, is_place, is_there};
use crate::consts::{ConstEnv, eval_const};
use crate::emit::symbol;
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

impl Lower<'_, '_> {
    /// The call `e` of `callee`; `dest` is where an aggregate result goes,
    /// whose address is passed as a hidden first argument (abi.md 2.3).
    ///
    /// That address is made after the arguments, not before: an argument
    /// may be a chain of such calls (`x.checked_add(1).unwrap()...`), and
    /// an address made first would be live across all of it, one a link,
    /// for the register allocator to meet at once.
    pub(super) fn call(
        &mut self,
        e: &Expr,
        callee: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        if self.t.value_calls.contains_key(&e.id) {
            return self.value_call(e, callee, args, dest);
        }
        match self.t.program.uses[&callee.id] {
            Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..) => {
                let (sym, sig) = self.callee(e)?;
                let mut words = Vec::with_capacity(args.len() + 1);
                // A trait method called by path takes its receiver first.
                let recv = sig.receiver.map(|(mode, _)| (mode, self.ty(&args[0].expr)));
                let params =
                    recv.into_iter().chain(sig.params.iter().map(|p| (p.mode, p.ty.clone())));
                for ((mode, ty), a) in params.collect::<Vec<_>>().iter().zip(args) {
                    words.push(self.arg(*mode, ty, &a.expr, sig.external)?);
                }
                let dest = self.result_address(dest, &mut words);
                Ok(self.finish_call(&sym, &sig.ret, &words, dest))
            }
            Def::Builtin(b) if form(b).is_some() => self.format(e, args, dest),
            Def::Builtin(b) if parameters(b).is_some() => self.memory_builtin(callee, args, dest),
            Def::Builtin(b) => self.builtin(b, args),
            other => unreachable!("the checker calls functions, not {other:?}"),
        }
    }

    /// The symbol and signature of what the call `e` calls, at the
    /// instance its type arguments make here.
    pub(super) fn callee(&self, e: &Expr) -> R<(String, Sig)> {
        self.instance(&self.t.calls[&e.id])
    }

    /// The same of a callee, for the calls of a form.
    pub(super) fn instance(&self, c: &Callee) -> R<(String, Sig)> {
        let here = self.inst.as_ref().expect("only the program's functions make calls");
        Ok(match mono::resolve(self.t, here, c)? {
            Some(inst) => (mono::symbol(self.t, &inst), mono::sig(self.t, &inst)),
            // An `extern fn`, which is never generic.
            None => (symbol(self.t, c.item), self.t.sigs[&c.item].clone()),
        })
    }

    /// A method call: a method's, an integer's, or `clone` or `len`. Each
    /// is a function of its own, so a chain of calls costs only its kind's
    /// frame a level (detrytus #164).
    pub(super) fn method_call(
        &mut self,
        e: &Expr,
        recv: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        let ExprKind::MethodCall { name, .. } = &e.kind else { unreachable!("a method call") };
        if self.t.methods.contains_key(&e.id) {
            self.method_instance_call(e, recv, args, dest)
        } else if self.ty(recv).is_int() && name != "clone" {
            // An integer's `clone` is a derived trait's, as any type's.
            self.primitive_method(e, name, recv, args, dest)
        } else {
            self.known_method(name, recv, args, dest)
        }
    }

    /// A call of a method, at its instance.
    fn method_instance_call(
        &mut self,
        e: &Expr,
        recv: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        let (sym, sig) = self.callee(e)?;
        let (mode, _) = sig.receiver.expect("a method has a receiver");
        let mut words = Vec::with_capacity(args.len() + 2);
        words.push(self.arg(mode, &self.ty(recv), recv, false)?);
        for (p, a) in sig.params.iter().zip(args) {
            words.push(self.arg(p.mode, &p.ty, &a.expr, false)?);
        }
        let dest = self.result_address(dest, &mut words);
        Ok(self.finish_call(&sym, &sig.ret, &words, dest))
    }

    /// `clone`, and `len` of an array or a slice.
    fn known_method(
        &mut self,
        name: &str,
        recv: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        debug_assert!(args.is_empty());
        if name == "clone" {
            // `Clone` is only derived, of parts that all have it, and none
            // that needs dropping has: so the copy is the value's trytes.
            let ty = self.ty(recv);
            return match dest {
                Some(d) => {
                    let (b, o) = self.memory(recv)?;
                    self.copy(d, &Loc::Mem(b, o), &ty);
                    Ok(vec![self.address_of(d)])
                }
                None => self.value_as(recv, &ty),
            };
        }
        // `len`, of an array or a slice. The receiver is still evaluated,
        // for an index inside it and its bounds check.
        match self.ty(recv) {
            Ty::Array(_, n) => {
                self.memory(recv)?;
                Ok(vec![self.int(i128::from(n))])
            }
            Ty::Slice(_) => Ok(vec![self.value(recv)?[1]]),
            other => unreachable!("the checker gives `len` to arrays and slices, not {other:?}"),
        }
    }

    /// The address of `dest`, where an aggregate result goes, made now,
    /// after the arguments (`call`), and put before them in `words`.
    pub(super) fn result_address(
        &mut self,
        dest: Option<&Loc>,
        words: &mut Vec<Vec<Reg>>,
    ) -> Option<Reg> {
        let d = self.address_of(dest?);
        words.insert(0, vec![d]);
        Some(d)
    }

    /// Calls `sym` with `args` (the hidden result address first, if
    /// any) and gives its result: the result address for an aggregate.
    pub(super) fn finish_call(
        &mut self,
        sym: &str,
        ret: &Ty,
        args: &[Vec<Reg>],
        dest: Option<Reg>,
    ) -> Vec<Reg> {
        debug_assert_eq!(
            dest.is_some(),
            width(self.t, ret).is_none(),
            "a result address for an aggregate"
        );
        let results = if dest.is_some() { 0 } else { words(self.t, ret) };
        let out = self.emit_call(sym, args, results);
        dest.map_or(out, |d| vec![d])
    }

    /// An argument's words for a parameter of mode `mode` and type `ty`
    /// (docs/tryst.md 7, R17): a scalar's value, a slice's address and
    /// length, or an address: an `inout` place's, a `let` aggregate's
    /// place, or a temporary's. A `sink` parameter, and any aggregate an
    /// `extern fn` takes, gets a copy the callee may change (abi.md 2.2):
    /// a value that is not a place is already a temporary of its own.
    pub(super) fn arg(&mut self, mode: Mode, ty: &Ty, e: &Expr, external: bool) -> R<Vec<Reg>> {
        if !by_address(self.t, mode, ty) {
            return self.value_as(e, ty);
        }
        if mode == Mode::Inout {
            if is_place(self.t, e) {
                return Ok(vec![self.address(e)?]);
            }
            // A closure or a function written where an `inout` parameter
            // takes it: a temporary the callee may change (section 24).
            let loc = self.allocate(ty);
            self.init_at(&loc, ty, e)?;
            return Ok(vec![self.address_of(&loc)]);
        }
        if is_there(self.t, e) && !(external || mode == Mode::Sink) {
            return Ok(vec![self.address(e)?]);
        }
        self.value_as(e, ty)
    }

    /// Calls `sym` with `args`, each argument's words in order, and gives
    /// the `results` words it returns.
    pub(super) fn emit_call(&mut self, sym: &str, args: &[Vec<Reg>], results: usize) -> Vec<Reg> {
        self.call_as("call", sym, args, results)
    }

    /// Calls `tryst_panic` with the message `msg`. It never returns
    /// (section 9), which the back end is told (`callnr`): nothing is
    /// live after it, and a function whose only calls are panics keeps
    /// no `ra` and can be copied into its callers.
    fn call_panic(&mut self, msg: Vec<Reg>) {
        self.call_as("callnr", "tryst_panic", &[msg], 0);
    }

    /// A call of `sym` by the back end's `op`, `call` or `callnr`.
    fn call_as(&mut self, op: &str, sym: &str, args: &[Vec<Reg>], results: usize) -> Vec<Reg> {
        let widths: Vec<usize> = args.iter().map(Vec::len).collect();
        let slots = arg_slots(&widths);
        let pairs: Vec<(Reg, ArgSlot)> = args
            .iter()
            .zip(&slots)
            .flat_map(|(a, s)| a.iter().copied().zip(s.iter().copied()))
            .collect();
        let stack = pairs.iter().filter(|(_, s)| matches!(s, ArgSlot::Stack(_))).count();
        if stack > 0 {
            // The caller makes the room and owns it (abi.md 2.2). Filled
            // top down, so its first store is within a word of the
            // caller's sp and an area of many pages cannot step over the
            // stack's guard (docs/tryst.md section 9).
            self.emit(format!("addi  sp, sp, {}", -3 * stack as i128));
            for (r, s) in pairs.iter().rev() {
                if let ArgSlot::Stack(j) = s {
                    self.emit(format!("sw    {r}, {}(sp)", 3 * j));
                }
            }
        }
        // The last register first: a value moving down one register, as
        // when a function passes its own parameters on shifted, leaves
        // its old register before that register is written.
        let mut regs = 0;
        for (r, s) in pairs.iter().rev() {
            if let ArgSlot::Reg(i) = s {
                self.emit(format!("mv    {}, {r}", ARGS[*i]));
                regs = regs.max(i + 1);
            }
        }
        // The count tells the back end which registers the call reads.
        self.emit(format!("{op:<5} {sym}, {regs}"));
        if stack > 0 {
            self.emit(format!("addi  sp, sp, {}", 3 * stack as i128));
        }
        (0..results)
            .map(|i| {
                let r = self.vreg();
                self.emit(format!("mv    {r}, {}", ARGS[i]));
                r
            })
            .collect()
    }

    /// Calls `tryst_panic` with `message`; it never returns.
    pub(super) fn panic_with(&mut self, message: &str) {
        let trytes: Vec<i64> = message.chars().map(|c| c as i64).collect();
        let label = self.m.data.string(&trytes);
        let (addr, len) = (self.vreg(), self.int(trytes.len() as i128));
        self.emit(format!("la    {addr}, {label}"));
        self.call_panic(vec![addr, len]);
    }

    /// `panic`, `assert`, `assert_eq` and `builtin::NAME` (section 9),
    /// and the debug asserts, which reach here only in a build that runs
    /// them (`strip` takes them out of every other).
    fn builtin(&mut self, b: &str, args: &[Arg]) -> R<Vec<Reg>> {
        match b {
            "panic" => {
                let msg = self.value_as(&args[0].expr, &Ty::Slice(Box::new(Ty::Tryte)))?;
                self.call_panic(msg);
                return Ok(Vec::new());
            }
            "assert" | "debug_assert" => {
                let ok = self.new_label();
                self.branch(&args[0].expr, &ok, true)?;
                self.panic_with("assert failed");
                self.label(&ok);
                return Ok(Vec::new());
            }
            "assert_eq" | "debug_assert_eq" => {
                let (l, r) = (&args[0].expr, &args[1].expr);
                let ty = match self.ty(l) {
                    Ty::Never => self.ty(r),
                    t => t,
                };
                let a = self.value_as(l, &ty)?;
                let b = self.value_as(r, &ty)?;
                let ok = self.new_label();
                self.compare(BinOp::Eq, &ty, &a, &b, &ok, true);
                self.panic_with("assert_eq failed");
                self.label(&ok);
                return Ok(Vec::new());
            }
            _ if signature(b).is_some() => return self.atomic(b, args),
            "bsum" => {
                let sum = self.value_as(&args[0].expr, &Ty::Word)?[0];
                let octets = self.value_as(&args[1].expr, &Ty::Slice(Box::new(Ty::Tryte)))?;
                // `bsum` changes all three of its registers, so it gets
                // copies of the sum, the address and the count.
                let [r, p, n] = [sum, octets[0], octets[1]].map(|from| {
                    let to = self.vreg();
                    self.emit(format!("mv    {to}, {from}"));
                    to
                });
                self.emit(format!("bsum  {r}, {p}, {n}"));
                return Ok(vec![r]);
            }
            // The checker has made sure it is a place; `addressed` gave a
            // local at its root a home in memory.
            "addr" | "addr_mut" => return Ok(vec![self.address(&args[0].expr)?]),
            _ => {}
        }
        // The positions that must be constants; the checker has held them
        // to the ISA's limits (R32).
        let constant: &[usize] = match b {
            "tlut" => &[2],
            "tex" => &[1, 2],
            "tins" => &[2, 3],
            "csrr" => &[0],
            _ => &[],
        };
        let mut consts = Vec::new();
        let mut vals = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if constant.contains(&i) {
                consts.push(self.const_arg(&a.expr)?);
            } else {
                // Every argument, Word or Float, is one word.
                vals.push(self.value_as(&a.expr, &Ty::Word)?[0]);
            }
        }
        Ok(vec![match b {
            "abs" | "tabs" | "lzt" | "tzt" | "nzt" | "fsqrt" | "fclass" => self.op2(b, vals[0]),
            // Rounding to nearest, the all-zero mode field (isa.md 7.11);
            // `as Word` is `fcvt.i.f.rtz`.
            "fround" => self.op2("fcvt.i.f", vals[0]),
            // The same trits read as the other type: no instruction.
            "trits" | "float" => {
                let r = self.vreg();
                self.emit(format!("mv    {r}, {}", vals[0]));
                r
            }
            "fma" => {
                let r = self.vreg();
                self.emit(format!("fma   {r}, {}, {}, {}", vals[0], vals[1], vals[2]));
                r
            }
            "tlut" => {
                let r = self.vreg();
                self.emit(format!("tlut  {r}, {}, {}, {}", vals[0], vals[1], consts[0]));
                r
            }
            "tex" => {
                let r = self.vreg();
                self.emit(format!("tex   {r}, {}, {}, {}", vals[0], consts[0], consts[1]));
                r
            }
            "tins" => {
                // `tins` changes a field of its destination in place.
                let r = self.vreg();
                self.emit(format!("mv    {r}, {}", vals[0]));
                self.emit(format!("tins  {r}, {}, {}, {}", vals[1], consts[0], consts[1]));
                r
            }
            // By number: a name could be taken for a function's.
            "csrr" => {
                let r = self.vreg();
                self.emit(format!("csrr  {r}, {}", consts[0]));
                r
            }
            "sys" => {
                for (i, v) in vals.iter().enumerate().rev() {
                    self.emit(format!("mv    {}, {v}", ARGS[i]));
                }
                self.emit(format!("sys   {}", vals.len()));
                let r = self.vreg();
                self.emit(format!("mv    {r}, a0"));
                r
            }
            _ => self.op3(b, vals[0], vals[1]),
        }])
    }

    /// The value of a builtin's constant argument.
    pub(super) fn const_arg(&self, e: &Expr) -> R<i128> {
        let env = ConstEnv {
            uses: &self.t.program.uses,
            types: &self.t.types,
            consts: &self.t.consts,
            file: &self.file,
        };
        eval_const(e, &env)
    }
}
