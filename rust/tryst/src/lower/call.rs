//! Calls (docs/tryst.md sections 6, 7 and 9, abi.md 2): functions and
//! `extern fn`s, builtins, and panics. Arguments are evaluated left to
//! right (R37 M6) into registers of their own, then moved to `a0`..`a5`
//! and the stack just before the call.

use super::place::is_place;
use super::{ARGS, ArgSlot, Lower, R, Reg, arg_slots, by_address, width, words};
use crate::consts::{ConstEnv, eval_const};
use crate::emit::symbol;
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::{TRYTE_TRITS, Ty, WORD_TRITS};

/// The largest nine-trit table `tlut` takes (isa.md 7.5).
const TABLE_MAX: i128 = (3i128.pow(TRYTE_TRITS) - 1) / 2;

impl Lower<'_, '_> {
    /// A call; `dest` is where an aggregate result goes, which is passed
    /// as a hidden first argument (abi.md 2.3).
    pub(super) fn call(
        &mut self,
        e: &Expr,
        callee: &Expr,
        args: &[Arg],
        dest: Option<Reg>,
    ) -> R<Vec<Reg>> {
        let def = self.t.program.uses[&callee.id];
        match def {
            Def::Fn(_) | Def::Method(..) => {
                let sig = self.t.sigs[&def].clone();
                let mut words = Vec::with_capacity(args.len() + 1);
                words.extend(dest.map(|d| vec![d]));
                for (p, a) in sig.params.iter().zip(args) {
                    words.push(self.arg(p.mode, &p.ty, &a.expr, sig.external)?);
                }
                Ok(self.finish_call(def, &sig.ret, &words, dest))
            }
            Def::Builtin(b) => self.builtin(b, callee, args, e.line),
            other => unreachable!("the checker calls functions, not {other:?}"),
        }
    }

    pub(super) fn method_call(
        &mut self,
        e: &Expr,
        recv: &Expr,
        args: &[Arg],
        dest: Option<Reg>,
    ) -> R<Vec<Reg>> {
        if let Some(&def) = self.t.methods.get(&e.id) {
            let sig = self.t.sigs[&def].clone();
            let (mode, _) = sig.receiver.expect("a method has a receiver");
            let mut words = Vec::with_capacity(args.len() + 2);
            words.extend(dest.map(|d| vec![d]));
            words.push(self.arg(mode, &self.ty(recv), recv, false)?);
            for (p, a) in sig.params.iter().zip(args) {
                words.push(self.arg(p.mode, &p.ty, &a.expr, false)?);
            }
            return Ok(self.finish_call(def, &sig.ret, &words, dest));
        }
        // `len`, of an array or a slice. The receiver is still evaluated,
        // for an index inside it and its bounds check.
        debug_assert!(args.is_empty());
        match self.ty(recv) {
            Ty::Array(_, n) => {
                self.memory(recv)?;
                Ok(vec![self.int(i128::from(n))])
            }
            Ty::Slice(_) => Ok(vec![self.value(recv)?[1]]),
            other => unreachable!("the checker gives `len` to arrays and slices, not {other:?}"),
        }
    }

    /// Calls `def` with `args` (the hidden result address first, if
    /// any) and gives its result: the result address for an aggregate.
    fn finish_call(
        &mut self,
        def: Def,
        ret: &Ty,
        args: &[Vec<Reg>],
        dest: Option<Reg>,
    ) -> Vec<Reg> {
        debug_assert_eq!(dest.is_some(), width(ret).is_none(), "a result address for an aggregate");
        let results = if dest.is_some() { 0 } else { words(ret) };
        let out = self.emit_call(&symbol(self.t, def), args, results);
        dest.map_or(out, |d| vec![d])
    }

    /// An argument's words for a parameter of mode `mode` and type `ty`
    /// (docs/tryst.md 7, R17): a scalar's value, a slice's address and
    /// length, or an address: an `inout` place's, a `let` aggregate's
    /// place, or a temporary's. A `sink` parameter, and any aggregate an
    /// `extern fn` takes, gets a copy the callee may change (abi.md 2.2):
    /// a value that is not a place is already a temporary of its own.
    fn arg(&mut self, mode: Mode, ty: &Ty, e: &Expr, external: bool) -> R<Vec<Reg>> {
        if !by_address(mode, ty) {
            return self.value_as(e, ty);
        }
        if mode == Mode::Inout {
            return Ok(vec![self.address(e)?]);
        }
        if is_place(self.t, e) && !(external || mode == Mode::Sink) {
            return Ok(vec![self.address(e)?]);
        }
        self.value_as(e, ty)
    }

    /// Calls `sym` with `args`, each argument's words in order, and gives
    /// the `results` words it returns.
    pub(super) fn emit_call(&mut self, sym: &str, args: &[Vec<Reg>], results: usize) -> Vec<Reg> {
        let widths: Vec<usize> = args.iter().map(Vec::len).collect();
        let slots = arg_slots(&widths);
        let pairs: Vec<(Reg, ArgSlot)> = args
            .iter()
            .zip(&slots)
            .flat_map(|(a, s)| a.iter().copied().zip(s.iter().copied()))
            .collect();
        let stack = pairs.iter().filter(|(_, s)| matches!(s, ArgSlot::Stack(_))).count();
        if stack > 0 {
            // The caller makes the room and owns it (abi.md 2.2).
            self.emit(format!("addi  sp, sp, {}", -3 * stack as i128));
            for (r, s) in &pairs {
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
        self.emit(format!("call  {sym}, {regs}"));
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
        self.emit_call("tryst_panic", &[vec![addr, len]], 0);
    }

    /// `panic`, `assert`, `assert_eq` and `builtin::NAME` (section 9).
    fn builtin(&mut self, b: &str, callee: &Expr, args: &[Arg], line: usize) -> R<Vec<Reg>> {
        match b {
            "panic" => {
                let msg = self.value_as(&args[0].expr, &Ty::Slice(Box::new(Ty::Tryte)))?;
                self.emit_call("tryst_panic", &[msg], 0);
                return Ok(Vec::new());
            }
            "assert" => {
                let ok = self.new_label();
                self.branch(&args[0].expr, &ok, true)?;
                self.panic_with("assert failed");
                self.label(&ok);
                return Ok(Vec::new());
            }
            "assert_eq" => {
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
            _ => {}
        }
        let ExprKind::Path(path) = &callee.kind else { unreachable!("a path") };
        let shown = path.join("::");
        // The positions that must be constants, checked against the ISA
        // here (R32): tlut's table (isa.md 7.5), tex's and tins's field
        // (7.3).
        let constant: &[usize] = match b {
            "tlut" => &[2],
            "tex" => &[1, 2],
            "tins" => &[2, 3],
            _ => &[],
        };
        let mut consts = Vec::new();
        let mut vals = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if constant.contains(&i) {
                consts.push(self.const_arg(&a.expr)?);
            } else {
                vals.push(self.value_as(&a.expr, &Ty::Word)?[0]);
            }
        }
        match b {
            "tlut" if consts[0].abs() > TABLE_MAX => {
                return self.err(
                    line,
                    format!(
                        "`{shown}` takes a nine-trit table, from {} to {TABLE_MAX} (isa.md 7.5), not {}",
                        -TABLE_MAX, consts[0]
                    ),
                );
            }
            "tex" | "tins" => {
                let (pos, len) = (consts[0], consts[1]);
                if pos < 0 || len < 1 || pos + len > i128::from(WORD_TRITS) {
                    return self.err(
                        line,
                        format!(
                            "`{shown}` takes a field with 0 <= pos, 1 <= len and pos + len <= 27 (isa.md 7.3), not pos {pos} and len {len}"
                        ),
                    );
                }
            }
            _ => {}
        }
        Ok(vec![match b {
            "abs" | "tabs" | "lzt" | "tzt" | "nzt" => self.op2(b, vals[0]),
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
    fn const_arg(&self, e: &Expr) -> R<i128> {
        let env = ConstEnv {
            uses: &self.t.program.uses,
            types: &self.t.types,
            consts: &self.t.consts,
            file: &self.file,
        };
        eval_const(e, &env)
    }
}
