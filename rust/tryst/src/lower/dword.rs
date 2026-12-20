//! `DWord` arithmetic from word instructions (docs/tryst.md section 4):
//! a `DWord` is `high × 3^27 + low`, two words low first (R19), and its
//! operations wrap modulo 3^54. Shifts are done in line; division and
//! remainder call a helper function, emitted once into a program that
//! uses it.

use std::collections::{HashMap, HashSet};

use detrytus_tc::alloc;

use super::{ARGS, Lower, Module, R, Reg};
use crate::Error;
use crate::syntax::BinOp;
use crate::types::{Ty, WORD_TRITS};

/// The helper that gives a `DWord` quotient, truncated toward zero.
pub(crate) const DIV: &str = "tryst$ddiv";
/// The helper that gives a `DWord` remainder, with the dividend's sign.
pub(crate) const REM: &str = "tryst$drem";

/// The trits of a word, as a shift count.
const W: i128 = WORD_TRITS as i128;

impl Lower<'_, '_> {
    /// `a op b` on two `DWord`s (a shift's count is a `Word`, `b[0]`).
    pub(super) fn dword_arith(&mut self, op: BinOp, a: &[Reg], b: &[Reg]) -> Vec<Reg> {
        match op {
            BinOp::Add => self.dword_add(a, b),
            BinOp::Sub => {
                let nb = self.negate(&Ty::DWord, b);
                self.dword_add(a, &nb)
            }
            BinOp::Mul => {
                // (ah 3^27 + al)(bh 3^27 + bl) modulo 3^54: al bl in full
                // (mul and mulh), and the low words of the cross terms.
                let lo = self.op3("mul", a[0], b[0]);
                let carry = self.op3("mulh", a[0], b[0]);
                let x = self.op3("mul", a[0], b[1]);
                let y = self.op3("mul", a[1], b[0]);
                let s = self.op3("add", carry, x);
                vec![lo, self.op3("add", s, y)]
            }
            BinOp::Tmin | BinOp::Tmax => {
                let f = if op == BinOp::Tmin { "tmin" } else { "tmax" };
                vec![self.op3(f, a[0], b[0]), self.op3(f, a[1], b[1])]
            }
            BinOp::Shl => self.dword_shift(a, b[0]),
            BinOp::Shr => {
                let n = self.op2("neg", b[0]);
                self.dword_shift(a, n)
            }
            BinOp::Div | BinOp::Rem => {
                let helper = if op == BinOp::Div { DIV } else { REM };
                self.m.helpers.insert(helper);
                self.emit_call(helper, &[a.to_vec(), b.to_vec()], 2)
            }
            _ => unreachable!("comparisons are handled by binary"),
        }
    }

    /// `a + b` on two `DWord`s. The low words' sum wraps by at most one
    /// 3^27; that carry is `tcons(sign(al), cmp(bl, lo))`: with `al`
    /// positive the sum fell below `bl` exactly when it wrapped down, and
    /// the other way with `al` negative.
    pub(super) fn dword_add(&mut self, a: &[Reg], b: &[Reg]) -> Vec<Reg> {
        let lo = self.op3("add", a[0], b[0]);
        let sign = self.op3("cmp", a[0], "zero");
        let fell = self.op3("cmp", b[0], lo);
        let carry = self.op3("tcons", sign, fell);
        let hi = self.op3("add", a[1], b[1]);
        vec![lo, self.op3("add", hi, carry)]
    }

    /// A register whose sign is that of `a - b`, for two `DWord`s:
    /// 3 cmp(ah, bh) + cmp(al, bl).
    pub(super) fn dword_sign(&mut self, a: &[Reg], b: &[Reg]) -> Reg {
        let high = self.op3("cmp", a[1], b[1]);
        let low = self.op3("cmp", a[0], b[0]);
        let two = self.op3("add", high, high);
        let three = self.op3("add", two, high);
        self.op3("add", three, low)
    }

    /// `a` shifted left by the `Word` `n` trits, right when `n` is
    /// negative. Dropping trits is rounding to nearest in balanced
    /// ternary, so each word's part moves whole: left by `n >= 0`, low
    /// is `sh(al, n)` and high `sh(ah, n) + sh(al, n - 27)`, the low
    /// word's top trits; right by `m = -n`, low is `sh(al, -m) +
    /// sh(ah, 27 - m)`, the high word's bottom trits, and high is
    /// `sh(ah, -m)`. A count of 27 or more in `sh` gives 0, which makes
    /// both hold for every count, 54 and past giving 0 (isa.md 7.3).
    fn dword_shift(&mut self, a: &[Reg], n: Reg) -> Vec<Reg> {
        let out = [self.vreg(), self.vreg()];
        let (right, done) = (self.new_label(), self.new_label());
        self.emit(format!("bltz  {n}, {right}"));
        let lo = self.op3("sh", a[0], n);
        let k = self.vreg();
        self.emit(format!("addi  {k}, {n}, {}", -W));
        let top = self.op3("sh", a[0], k);
        let hi = self.op3("sh", a[1], n);
        let hi = self.op3("add", hi, top);
        self.emit(format!("mv    {}, {lo}", out[0]));
        self.emit(format!("mv    {}, {hi}", out[1]));
        self.emit(format!("j     {done}"));
        self.label(&right);
        let lo = self.op3("sh", a[0], n);
        let k = self.vreg();
        self.emit(format!("addi  {k}, {n}, {W}"));
        let bottom = self.op3("sh", a[1], k);
        let lo = self.op3("add", lo, bottom);
        let hi = self.op3("sh", a[1], n);
        self.emit(format!("mv    {}, {lo}", out[0]));
        self.emit(format!("mv    {}, {hi}", out[1]));
        self.label(&done);
        out.to_vec()
    }

    /// `x` into the registers `to`.
    fn set(&mut self, to: &[Reg], x: &[Reg]) {
        for (t, v) in to.iter().zip(x) {
            self.emit(format!("mv    {t}, {v}"));
        }
    }

    /// `x` negated when the `Trit` `s` is negative, else `x`.
    fn signed(&mut self, s: Reg, x: &[Reg]) -> Vec<Reg> {
        let out = [self.vreg(), self.vreg()];
        self.set(&out, x);
        let keep = self.new_label();
        self.emit(format!("bgez  {s}, {keep}"));
        let n = self.negate(&Ty::DWord, x);
        self.set(&out, &n);
        self.label(&keep);
        out.to_vec()
    }

    /// The body of `DIV` or `REM`: `a0, a1` over `a2, a3`.
    ///
    /// Both words of each operand in a word's range is the machine's own
    /// `div` or `rem`, which also traps on a zero divisor (isa.md 7.1);
    /// a zero divisor with a wide dividend gets there too. Otherwise it
    /// is long division on the magnitudes: the divisor is tripled while
    /// it stays at most the dividend, then each step takes it off the
    /// remainder at most twice, appending that digit to the quotient,
    /// and divides it by 3 again, which is exact. The signs come last:
    /// truncation toward zero, and a remainder with the dividend's sign.
    fn dword_divide(&mut self, rem: bool) {
        let a = [self.vreg(), self.vreg()];
        let b = [self.vreg(), self.vreg()];
        for (r, arg) in a.iter().chain(&b).zip(ARGS) {
            self.emit(format!("mv    {r}, {arg}"));
        }
        let out = [self.vreg(), self.vreg()];
        let (wide, nonzero, scale, go, step, last, done) = (
            self.new_label(),
            self.new_label(),
            self.new_label(),
            self.new_label(),
            self.new_label(),
            self.new_label(),
            self.new_label(),
        );
        self.emit(format!("bnez  {}, {wide}", a[1]));
        self.emit(format!("bnez  {}, {wide}", b[1]));
        let r = self.op3(if rem { "rem" } else { "div" }, a[0], b[0]);
        self.emit(format!("mv    {}, {r}", out[0]));
        self.emit(format!("mv    {}, zero", out[1]));
        self.emit(format!("j     {done}"));

        self.label(&wide);
        self.emit(format!("bnez  {}, {nonzero}", b[1]));
        self.emit(format!("bnez  {}, {nonzero}", b[0]));
        // Traps: cause +10, as a Word's division by zero.
        let trap = self.vreg();
        self.emit(format!("div   {trap}, {}, zero", a[0]));
        self.label(&nonzero);
        let zero = [self.int(0), self.int(0)];
        let s = self.dword_sign(&a, &zero);
        let sa = self.op3("cmp", s, "zero");
        let s = self.dword_sign(&b, &zero);
        let sb = self.op3("cmp", s, "zero");
        let big_a = self.signed(sa, &a);
        let big_b = self.signed(sb, &b);

        // The divisor times 3^n, the largest at most the dividend.
        let d = [self.vreg(), self.vreg()];
        self.set(&d, &big_b);
        let n = self.int(0);
        self.label(&scale);
        let neg_d = self.negate(&Ty::DWord, &d);
        let t1 = self.dword_add(&big_a, &neg_d);
        self.compare(BinOp::Lt, &Ty::DWord, &t1, &d, &go, true);
        let t2 = self.dword_add(&t1, &neg_d);
        self.compare(BinOp::Lt, &Ty::DWord, &t2, &d, &go, true);
        let tripled = self.dword_shift_by(&d, 1);
        self.set(&d, &tripled);
        self.emit(format!("addi  {n}, {n}, 1"));
        self.emit(format!("j     {scale}"));

        self.label(&go);
        let q = [self.int(0), self.int(0)];
        let r = [self.vreg(), self.vreg()];
        self.set(&r, &big_a);
        let one = [self.int(1), self.int(0)];
        self.label(&step);
        let q3 = self.dword_shift_by(&q, 1);
        self.set(&q, &q3);
        for _ in 0..2 {
            let skip = self.new_label();
            self.compare(BinOp::Lt, &Ty::DWord, &r, &d, &skip, true);
            let neg_d = self.negate(&Ty::DWord, &d);
            let less = self.dword_add(&r, &neg_d);
            self.set(&r, &less);
            let more = self.dword_add(&q, &one);
            self.set(&q, &more);
            self.label(&skip);
        }
        self.emit(format!("beqz  {n}, {last}"));
        let third = self.dword_shift_by(&d, -1);
        self.set(&d, &third);
        self.emit(format!("addi  {n}, {n}, -1"));
        self.emit(format!("j     {step}"));

        self.label(&last);
        let v = if rem {
            self.signed(sa, &r)
        } else {
            let s = self.op3("mul", sa, sb);
            self.signed(s, &q)
        };
        self.set(&out, &v);
        self.label(&done);
        self.emit(format!("mv    a0, {}", out[0]));
        self.emit(format!("mv    a1, {}", out[1]));
    }

    /// `a` shifted by the constant `n`, `-26 <= n <= 26`.
    fn dword_shift_by(&mut self, a: &[Reg], n: i128) -> Vec<Reg> {
        let edge = if n >= 0 { n - W } else { n + W };
        let (lo, hi) = (self.vreg(), self.vreg());
        let part = self.vreg();
        if n >= 0 {
            self.emit(format!("shi   {lo}, {}, {n}", a[0]));
            self.emit(format!("shi   {part}, {}, {edge}", a[0]));
            let h = self.vreg();
            self.emit(format!("shi   {h}, {}, {n}", a[1]));
            self.emit(format!("add   {hi}, {h}, {part}"));
        } else {
            let l = self.vreg();
            self.emit(format!("shi   {l}, {}, {n}", a[0]));
            self.emit(format!("shi   {part}, {}, {edge}", a[1]));
            self.emit(format!("add   {lo}, {l}, {part}"));
            self.emit(format!("shi   {hi}, {}, {n}", a[1]));
        }
        vec![lo, hi]
    }
}

/// The helper `sym` (`DIV` or `REM`), with its label.
pub(crate) fn helper(m: &mut Module, file: &str, sym: &'static str) -> R<Vec<String>> {
    let t = m.t;
    let mut l = Lower {
        t,
        m,
        inst: None,
        file: file.to_string(),
        sym: sym.to_string(),
        body: Vec::new(),
        labels: 0,
        slots: 0,
        locals: HashMap::new(),
        addressed: HashSet::new(),
        loops: Vec::new(),
        ret: Ty::DWord,
        unit_main: false,
        ret_slot: None,
        oob: None,
    };
    l.dword_divide(sym == REM);
    let body = std::mem::take(&mut l.body);
    let done =
        alloc::finish(alloc::Func { name: sym, results: 2, slots: 0, stack_params: false, body })
            .map_err(|e| Error::new(file, 0, e))?;
    let mut out = vec![format!("{sym}:")];
    out.extend(done);
    Ok(out)
}
